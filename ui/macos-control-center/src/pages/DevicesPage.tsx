import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowRight,
  ChevronDown,
  ChevronRight,
  Copy,
  KeyRound,
  Laptop,
  MoreHorizontal,
  Pencil,
  Pin,
  Power,
  Radar,
  RefreshCw,
  Search,
  Server,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Trash2,
  Wifi,
  Zap,
} from 'lucide-react';
import { WebLanHost, WebRecent, WebServerDevice, WebState, postCommand } from '../types';
import { PlatformBadge, StatusDot } from '../components/Primitives';
import { detectTargetKind } from '../components/Modals';

interface MergedCloudDevice {
  dev: WebServerDevice;
  displayName: string;
  pinned: boolean;
  remark: string;
  lastConnected: number;
  lastConnectedLabel: string;
  serverRecentKey: string;
  directRecent: WebRecent | null;
  lanHost: WebLanHost | null;
}

function ActionMenu({
  open,
  onToggle,
  onClose,
  children,
}: {
  open: boolean;
  onToggle: () => void;
  onClose: () => void;
  children: React.ReactNode;
}) {
  const btnRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ top?: number; bottom?: number; right: number } | null>(null);

  useEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const updatePos = () => {
      const btn = btnRef.current;
      if (!btn) return;
      const rect = btn.getBoundingClientRect();
      const spaceBelow = window.innerHeight - rect.bottom;
      const right = Math.max(12, window.innerWidth - rect.right);
      if (spaceBelow >= 280 || spaceBelow >= rect.top) {
        setPos({ top: rect.bottom + 6, right });
      } else {
        setPos({ bottom: window.innerHeight - rect.top + 6, right });
      }
    };
    updatePos();
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (
        menuRef.current &&
        !menuRef.current.contains(target) &&
        btnRef.current &&
        !btnRef.current.contains(target)
      ) {
        onClose();
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKey);
    window.addEventListener('scroll', onClose, true);
    window.addEventListener('resize', updatePos);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onClose, true);
      window.removeEventListener('resize', updatePos);
    };
  }, [open, onClose]);

  return (
    <div className="relative" onDoubleClick={(e) => e.stopPropagation()}>
      <button
        ref={btnRef}
        type="button"
        onClick={(e) => {
          e.stopPropagation();
          onToggle();
        }}
        className={`flex h-8 w-8 items-center justify-center rounded-xl border transition cursor-pointer ${
          open
            ? 'border-indigo-400/40 bg-indigo-500/18 text-white'
            : 'border-white/[0.08] bg-white/[0.03] text-zinc-400 hover:bg-white/[0.08] hover:text-white'
        }`}
        aria-label="More actions"
      >
        <MoreHorizontal className="h-4 w-4" />
      </button>
      {open && pos && (
        <div
          ref={menuRef}
          onClick={(e) => e.stopPropagation()}
          style={{
            position: 'fixed',
            top: pos.top,
            bottom: pos.bottom,
            right: pos.right,
          }}
          className="animate-modal-in z-50 w-56 rounded-2xl border border-white/[0.12] bg-[#151824]/98 p-1.5 shadow-[0_20px_50px_rgba(0,0,0,0.78)] backdrop-blur-xl"
        >
          {children}
        </div>
      )}
    </div>
  );
}

function MenuItem({
  icon,
  label,
  hint,
  danger = false,
  disabled = false,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  hint?: string;
  danger?: boolean;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className={`w-full flex items-center justify-between gap-2 rounded-xl px-2.5 py-2 text-left text-xs transition cursor-pointer disabled:opacity-35 disabled:cursor-not-allowed ${
        danger
          ? 'text-rose-300 hover:bg-rose-500/15'
          : 'text-zinc-200 hover:bg-white/[0.08] hover:text-white'
      }`}
    >
      <span className="flex items-center gap-2 min-w-0">
        <span className={danger ? 'text-rose-400' : 'text-zinc-400'}>{icon}</span>
        <span className="truncate">{label}</span>
      </span>
      {hint && <span className="shrink-0 text-[10.5px] font-mono-num text-zinc-500">{hint}</span>}
    </button>
  );
}

export function DevicesPage({
  state,
  onOpenUnlock,
  onOpenRecentDetail,
  onOpenServerModal,
  onOpenQuickConnect,
  onGoHost,
  onConfirmPower,
}: {
  state: WebState;
  onOpenUnlock: (targetKey: string, label: string, hasUnlock: boolean, autoUnlock: boolean) => void;
  onOpenRecentDetail: (recent: WebRecent) => void;
  onOpenServerModal: () => void;
  onOpenQuickConnect: () => void;
  onGoHost: () => void;
  onConfirmPower: (dev: WebServerDevice, action: 'wake' | 'reboot' | 'shutdown') => void;
}) {
  const zh = state.effectiveLang === 'zh';
  const signedIn = !!state.account;
  const localDeviceId = state.localDevice?.deviceId || '';

  // Guest / logged-out direct connect form state
  const [address, setAddress] = useState(state.prefs.directAddress || '');
  const [code, setCode] = useState('');
  const [authMode, setAuthMode] = useState<'auto' | 'code' | 'ask'>('auto');
  const [dropdownOpen, setDropdownOpen] = useState(false);
  const dropdownRef = useRef<HTMLDivElement>(null);

  const [query, setQuery] = useState('');
  const [openMenuId, setOpenMenuId] = useState<string | null>(null);
  const [showOffline, setShowOffline] = useState(true);

  useEffect(() => {
    if (!dropdownOpen) return;
    const onDown = (e: MouseEvent) => {
      if (dropdownRef.current && !dropdownRef.current.contains(e.target as Node)) {
        setDropdownOpen(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [dropdownOpen]);

  const detected = useMemo(() => detectTargetKind(address, zh), [address, zh]);
  const q = query.trim().toLowerCase();
  const match = (...fields: Array<string | undefined>) =>
    !q || fields.some((f) => f && f.toLowerCase().includes(q));

  // Index recents and LAN hosts by deviceId for zero-duplicate consolidation
  const { serverRecentById, directRecentById, lanById } = useMemo(() => {
    const sMap = new Map<string, WebRecent>();
    const dMap = new Map<string, WebRecent>();
    const lMap = new Map<string, WebLanHost>();
    for (const r of state.recents) {
      if (r.key.startsWith('server:')) {
        const id = r.deviceId || r.key.slice('server:'.length);
        if (id) sMap.set(id, r);
      } else if (r.deviceId) {
        const existing = dMap.get(r.deviceId);
        if (!existing || r.lastConnected > existing.lastConnected) {
          dMap.set(r.deviceId, r);
        }
      }
    }
    for (const h of state.lan.hosts) {
      if (h.deviceId) lMap.set(h.deviceId, h);
    }
    return { serverRecentById: sMap, directRecentById: dMap, lanById: lMap };
  }, [state.recents, state.lan.hosts]);

  // All controllable cloud devices (excluding this local Mac)
  const cloudDeviceIds = useMemo(() => {
    const ids = new Set<string>();
    for (const d of [...state.serverDevices, ...state.sharedDevices]) {
      ids.add(d.deviceId);
    }
    return ids;
  }, [state.serverDevices, state.sharedDevices]);

  const mergedCloud = useMemo<MergedCloudDevice[]>(() => {
    const all = [...state.serverDevices, ...state.sharedDevices].filter(
      (d) => !localDeviceId || d.deviceId !== localDeviceId,
    );
    return all
      .map((dev) => {
        const srvRec = serverRecentById.get(dev.deviceId) || null;
        const dirRec = directRecentById.get(dev.deviceId) || null;
        const lanHost = lanById.get(dev.deviceId) || null;
        const remark = (srvRec?.remark || dirRec?.remark || '').trim();
        const pinned = Boolean(srvRec?.pinned || dirRec?.pinned);
        const srvTs = srvRec?.lastConnected || 0;
        const dirTs = dirRec?.lastConnected || 0;
        const lastConnected = Math.max(srvTs, dirTs);
        const lastConnectedLabel =
          srvTs >= dirTs
            ? srvRec?.lastConnectedLabel || dirRec?.lastConnectedLabel || ''
            : dirRec?.lastConnectedLabel || srvRec?.lastConnectedLabel || '';
        return {
          dev,
          displayName: remark || dev.alias || dev.formattedId,
          pinned,
          remark,
          lastConnected,
          lastConnectedLabel,
          serverRecentKey: `server:${dev.deviceId}`,
          directRecent: dirRec,
          lanHost,
        };
      })
      .filter((item) =>
        match(
          item.displayName,
          item.dev.alias,
          item.dev.deviceId,
          item.dev.formattedId,
          item.dev.platformLabel,
          item.directRecent?.address,
        ),
      )
      .sort(
        (a, b) =>
          Number(b.pinned) - Number(a.pinned) ||
          Number(b.dev.online) - Number(a.dev.online) ||
          b.lastConnected - a.lastConnected ||
          a.displayName.localeCompare(b.displayName),
      );
  }, [
    state.serverDevices,
    state.sharedDevices,
    localDeviceId,
    serverRecentById,
    directRecentById,
    lanById,
    q,
  ]);

  const onlineCloud = useMemo(() => mergedCloud.filter((d) => d.dev.online), [mergedCloud]);
  const offlineCloud = useMemo(() => mergedCloud.filter((d) => !d.dev.online), [mergedCloud]);

  // External LAN hosts not already represented in cloud devices
  const externalLan = useMemo(
    () =>
      state.lan.hosts.filter(
        (h) =>
          (!localDeviceId || h.deviceId !== localDeviceId) &&
          (!signedIn || !cloudDeviceIds.has(h.deviceId)) &&
          match(h.name, h.deviceId, h.formattedId, h.address, h.platform),
      ),
    [state.lan.hosts, localDeviceId, signedIn, cloudDeviceIds, q],
  );

  // External / unbound recent devices:
  // - When signed in: exclude cloud devices (already unified above) & entries with no history
  // - When signed out: exclude server-only entries that require login when a direct entry already exists for the same deviceId
  const externalRecents = useMemo(() => {
    const directDeviceIds = new Set(
      state.recents
        .filter((r) => !r.key.startsWith('server:') && r.deviceId)
        .map((r) => r.deviceId),
    );
    return state.recents.filter((r) => {
      if (localDeviceId && r.deviceId === localDeviceId) return false;
      if (signedIn) {
        if (r.key.startsWith('server:')) return false;
        if (r.deviceId && cloudDeviceIds.has(r.deviceId)) return false;
      } else {
        if (r.key.startsWith('server:')) {
          if (r.lastConnected === 0) return false;
          if (r.deviceId && directDeviceIds.has(r.deviceId)) return false;
        }
      }
      return match(r.remark, r.hostName, r.address, r.deviceId, r.formattedId, r.platform);
    });
  }, [state.recents, localDeviceId, signedIn, cloudDeviceIds, q]);

  const totalVisibleDevices =
    mergedCloud.length + externalLan.length + externalRecents.length;
  const showSearch = totalVisibleDevices >= 3 || q.length > 0;

  const submitDirect = (e: React.FormEvent) => {
    e.preventDefault();
    const target = address.trim();
    if (!target) return;
    postCommand({
      type: 'quickConnect',
      address: target,
      code: authMode === 'code' ? code.trim() : '',
      ask: authMode === 'ask',
    });
    setCode('');
    setDropdownOpen(false);
  };

  const openCloudRemarkModal = (item: MergedCloudDevice) => {
    const existing = serverRecentById.get(item.dev.deviceId);
    onOpenRecentDetail(
      existing || {
        key: item.serverRecentKey,
        address: item.directRecent?.address || item.dev.formattedId,
        hostName: item.dev.alias,
        remark: item.remark,
        deviceId: item.dev.deviceId,
        formattedId: item.dev.formattedId,
        platform: item.dev.platform,
        pinned: item.pinned,
        favorite: false,
        trusted: true,
        lastConnected: item.lastConnected,
        lastConnectedLabel: item.lastConnectedLabel,
        wolMac: '',
        wolIp: '',
        wolPrefix: 24,
        unlockKey: `device:${item.dev.deviceId}`,
        hasUnlock: item.dev.hasUnlock,
        unlockAuto: item.dev.unlockAuto,
      },
    );
  };

  const renderCloudCard = (item: MergedCloudDevice) => {
    const { dev } = item;
    const online = dev.online;
    const unlockKey = `device:${dev.deviceId}`;
    const menuId = `cloud:${dev.deviceId}`;
    const menuOpen = openMenuId === menuId;

    return (
      <div
        key={dev.deviceId}
        onDoubleClick={() =>
          postCommand({ type: 'connectServerDevice', deviceId: dev.deviceId })
        }
        className={`rounded-2xl p-4.5 flex flex-col justify-between gap-4 relative select-none ${
          online
            ? 'obsidian-card-interactive'
            : 'border border-white/[0.055] bg-[#10121A]/75 hover:border-white/[0.11] hover:bg-[#131620]/90 transition'
        }`}
      >
        {/* Top identity & live status */}
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-center gap-3 min-w-0">
            <PlatformBadge platform={dev.platform} online={online} />
            <div className="min-w-0">
              <div className="flex items-center gap-1.5">
                <span
                  className={`truncate text-[15px] font-semibold tracking-[-0.01em] ${
                    online ? 'text-white' : 'text-zinc-300'
                  }`}
                >
                  {item.displayName}
                </span>
                {item.pinned && <Pin className="h-3 w-3 text-indigo-400 shrink-0" />}
                {dev.shared && (
                  <span className="rounded-md bg-violet-500/15 border border-violet-400/25 px-1.5 py-0.5 text-[10px] font-medium text-violet-300 shrink-0">
                    {zh ? '共享' : 'Shared'}
                  </span>
                )}
              </div>

              {/* Useful human metadata only */}
              <div className="mt-1 flex items-center gap-1.5 flex-wrap text-[11.5px] text-zinc-400">
                <span>{dev.platformLabel}</span>
                {item.lastConnectedLabel && (
                  <>
                    <span className="text-zinc-600">·</span>
                    <span className="text-zinc-400">
                      {zh ? `上次 ${item.lastConnectedLabel}` : `Last ${item.lastConnectedLabel}`}
                    </span>
                  </>
                )}
                {dev.hasUnlock && (
                  <span className="inline-flex items-center gap-1 rounded-md bg-emerald-500/12 border border-emerald-400/20 px-1.5 py-0.2 text-[10.5px] text-emerald-300">
                    <KeyRound className="h-2.5 w-2.5" />
                    <span>
                      {dev.unlockAuto
                        ? zh
                          ? '自动解锁'
                          : 'Auto-unlock'
                        : zh
                          ? '已存密码'
                          : 'Saved'}
                    </span>
                  </span>
                )}
                {item.lanHost && online && (
                  <span className="inline-flex items-center gap-1 rounded-md bg-sky-500/12 border border-sky-400/20 px-1.5 py-0.2 text-[10.5px] text-sky-300">
                    <Wifi className="h-2.5 w-2.5" />
                    <span>{zh ? '局域网' : 'LAN'}</span>
                  </span>
                )}
              </div>
            </div>
          </div>

          <div
            className={`shrink-0 inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-[11px] font-medium ${
              online
                ? 'border-emerald-400/25 bg-emerald-500/10 text-emerald-300'
                : 'border-white/[0.06] bg-white/[0.025] text-zinc-500'
            }`}
          >
            <StatusDot tone={online ? 'emerald' : 'zinc'} pulse={online} />
            <span>{online ? (zh ? '在线' : 'Online') : zh ? '离线' : 'Offline'}</span>
          </div>
        </div>

        {/* Bottom subtle ID + crisp single CTA & More Menu */}
        <div className="flex items-center justify-between gap-2 pt-3 border-t border-white/[0.05]">
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              postCommand({
                type: 'copyText',
                text: dev.deviceId,
                label: zh ? '设备 ID 已复制' : 'Device ID copied',
              });
            }}
            onDoubleClick={(e) => e.stopPropagation()}
            className="group inline-flex items-center gap-1.5 text-[11px] font-mono-num text-zinc-500 hover:text-zinc-300 transition cursor-pointer"
            title={zh ? '点击复制设备 ID' : 'Copy Device ID'}
          >
            <span>{dev.formattedId}</span>
            <Copy className="h-3 w-3 opacity-0 group-hover:opacity-100 transition" />
          </button>

          <div className="flex items-center gap-2">
            <ActionMenu
              open={menuOpen}
              onToggle={() => setOpenMenuId(menuOpen ? null : menuId)}
              onClose={() => setOpenMenuId(null)}
            >
              {item.lanHost && (
                <MenuItem
                  icon={<Wifi className="h-3.5 w-3.5 text-sky-400" />}
                  label={zh ? '局域网直连' : 'LAN Direct'}
                  hint={item.lanHost.address.split(':')[0]}
                  onClick={() => {
                    setOpenMenuId(null);
                    postCommand({
                      type: 'connectLan',
                      address: item.lanHost!.address,
                      deviceId: dev.deviceId,
                    });
                  }}
                />
              )}
              {item.directRecent && (
                <MenuItem
                  icon={<Zap className="h-3.5 w-3.5 text-sky-400" />}
                  label={zh ? '地址直连' : 'Direct IP'}
                  hint={item.directRecent.address.split(':')[0]}
                  onClick={() => {
                    setOpenMenuId(null);
                    postCommand({ type: 'connectRecent', key: item.directRecent!.key });
                  }}
                />
              )}
              {(item.lanHost || item.directRecent) && (
                <div className="my-1 border-t border-white/[0.06]" />
              )}
              <MenuItem
                icon={<Pin className="h-3.5 w-3.5" />}
                label={item.pinned ? (zh ? '取消置顶' : 'Unpin') : zh ? '置顶设备' : 'Pin to top'}
                onClick={() => {
                  setOpenMenuId(null);
                  postCommand({
                    type: 'updateRecent',
                    key: item.serverRecentKey,
                    pinned: !item.pinned,
                  });
                }}
              />
              <MenuItem
                icon={<Pencil className="h-3.5 w-3.5" />}
                label={zh ? '编辑备注' : 'Rename / Note'}
                onClick={() => {
                  setOpenMenuId(null);
                  openCloudRemarkModal(item);
                }}
              />
              <MenuItem
                icon={<KeyRound className="h-3.5 w-3.5" />}
                label={zh ? '锁屏自动解锁' : 'Auto-Unlock'}
                hint={dev.hasUnlock ? (dev.unlockAuto ? (zh ? '已开' : 'On') : zh ? '已存' : 'Saved') : undefined}
                onClick={() => {
                  setOpenMenuId(null);
                  onOpenUnlock(unlockKey, item.displayName, dev.hasUnlock, dev.unlockAuto);
                }}
              />
              {!dev.shared && (
                <>
                  <div className="my-1 border-t border-white/[0.06]" />
                  {!online && (
                    <MenuItem
                      icon={<Power className="h-3.5 w-3.5 text-sky-400" />}
                      label={zh ? '远程唤醒 (WoL)' : 'Wake (WoL)'}
                      disabled={!dev.supportWol || state.server.powerBusy}
                      onClick={() => {
                        setOpenMenuId(null);
                        onConfirmPower(dev, 'wake');
                      }}
                    />
                  )}
                  {online && (
                    <>
                      <MenuItem
                        icon={<RefreshCw className="h-3.5 w-3.5" />}
                        label={zh ? '重启设备' : 'Reboot'}
                        disabled={state.server.powerBusy}
                        onClick={() => {
                          setOpenMenuId(null);
                          onConfirmPower(dev, 'reboot');
                        }}
                      />
                      <MenuItem
                        icon={<Power className="h-3.5 w-3.5" />}
                        label={zh ? '关闭电源' : 'Shutdown'}
                        danger
                        disabled={state.server.powerBusy}
                        onClick={() => {
                          setOpenMenuId(null);
                          onConfirmPower(dev, 'shutdown');
                        }}
                      />
                    </>
                  )}
                </>
              )}
              <div className="my-1 border-t border-white/[0.06]" />
              <MenuItem
                icon={<Copy className="h-3.5 w-3.5" />}
                label={zh ? '复制设备 ID' : 'Copy Device ID'}
                onClick={() => {
                  setOpenMenuId(null);
                  postCommand({
                    type: 'copyText',
                    text: dev.deviceId,
                    label: zh ? '设备 ID 已复制' : 'Device ID copied',
                  });
                }}
              />
            </ActionMenu>

            {online ? (
              <button
                type="button"
                onClick={() =>
                  postCommand({ type: 'connectServerDevice', deviceId: dev.deviceId })
                }
                className="primary-cta inline-flex items-center gap-1.5 rounded-xl px-4 py-1.5 text-xs font-medium text-white cursor-pointer"
              >
                <span>{zh ? '进入桌面' : 'Connect'}</span>
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            ) : !dev.shared && dev.supportWol ? (
              <button
                type="button"
                disabled={state.server.powerBusy}
                onClick={() => onConfirmPower(dev, 'wake')}
                className="inline-flex items-center gap-1.5 rounded-xl border border-sky-400/25 bg-sky-500/12 px-3.5 py-1.5 text-xs font-medium text-sky-300 hover:bg-sky-500/20 transition cursor-pointer disabled:opacity-45"
              >
                <Power className="h-3.5 w-3.5" />
                <span>{zh ? '远程唤醒' : 'Wake'}</span>
              </button>
            ) : (
              <button
                type="button"
                onClick={() =>
                  postCommand({ type: 'connectServerDevice', deviceId: dev.deviceId })
                }
                className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.07] bg-white/[0.03] px-3.5 py-1.5 text-xs font-medium text-zinc-400 hover:bg-white/[0.07] hover:text-zinc-200 transition cursor-pointer"
              >
                <span>{zh ? '尝试连接' : 'Retry'}</span>
              </button>
            )}
          </div>
        </div>
      </div>
    );
  };

  const renderRecentCard = (item: WebRecent) => {
    const title = item.remark.trim() || item.hostName.trim() || item.address;
    const menuId = `rec:${item.key}`;
    const menuOpen = openMenuId === menuId;
    const isServer = item.key.startsWith('server:');
    const isAssist = item.key.startsWith('assist:');
    const kindLabel = isServer
      ? zh
        ? '云端'
        : 'Cloud'
      : isAssist
        ? zh
          ? '协助'
          : 'Assist'
        : zh
          ? '直连'
          : 'Direct';

    return (
      <div
        key={item.key}
        onDoubleClick={() => postCommand({ type: 'connectRecent', key: item.key })}
        className="obsidian-card-interactive rounded-2xl p-4.5 flex flex-col justify-between gap-4 relative select-none"
      >
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-center gap-3 min-w-0">
            <PlatformBadge platform={item.platform || 'windows'} online />
            <div className="min-w-0">
              <div className="flex items-center gap-1.5">
                <span className="truncate text-[15px] font-semibold tracking-[-0.01em] text-white">
                  {title}
                </span>
                {item.pinned && <Pin className="h-3 w-3 text-indigo-400 shrink-0" />}
                {item.trusted && (
                  <span title={zh ? '受信任设备' : 'Trusted'} className="inline-flex shrink-0">
                    <ShieldCheck className="h-3.5 w-3.5 text-emerald-400" />
                  </span>
                )}
              </div>
              <div className="mt-1 flex items-center gap-1.5 flex-wrap text-[11.5px] text-zinc-400">
                <span className="font-mono-num truncate max-w-[200px]">{item.address}</span>
                {item.lastConnectedLabel && (
                  <>
                    <span className="text-zinc-600">·</span>
                    <span>{item.lastConnectedLabel}</span>
                  </>
                )}
                {item.hasUnlock && (
                  <span className="inline-flex items-center gap-1 rounded-md bg-emerald-500/12 border border-emerald-400/20 px-1.5 py-0.2 text-[10.5px] text-emerald-300">
                    <KeyRound className="h-2.5 w-2.5" />
                    <span>{zh ? '自动解锁' : 'Unlock'}</span>
                  </span>
                )}
              </div>
            </div>
          </div>

          <span className="shrink-0 rounded-full border border-white/[0.07] bg-white/[0.03] px-2.5 py-0.5 text-[10.5px] text-zinc-400">
            {kindLabel}
          </span>
        </div>

        <div className="flex items-center justify-between gap-2 pt-3 border-t border-white/[0.05]">
          <span className="text-[11px] font-mono-num text-zinc-500 truncate">
            {item.formattedId || item.platform || '—'}
          </span>

          <div className="flex items-center gap-2">
            <ActionMenu
              open={menuOpen}
              onToggle={() => setOpenMenuId(menuOpen ? null : menuId)}
              onClose={() => setOpenMenuId(null)}
            >
              <MenuItem
                icon={<Pin className="h-3.5 w-3.5" />}
                label={item.pinned ? (zh ? '取消置顶' : 'Unpin') : zh ? '置顶设备' : 'Pin to top'}
                onClick={() => {
                  setOpenMenuId(null);
                  postCommand({
                    type: 'updateRecent',
                    key: item.key,
                    pinned: !item.pinned,
                  });
                }}
              />
              <MenuItem
                icon={<KeyRound className="h-3.5 w-3.5" />}
                label={zh ? '锁屏自动解锁' : 'Auto-Unlock'}
                hint={item.hasUnlock ? (zh ? '已存' : 'Saved') : undefined}
                onClick={() => {
                  setOpenMenuId(null);
                  onOpenUnlock(item.unlockKey, title, item.hasUnlock, item.unlockAuto);
                }}
              />
              <MenuItem
                icon={<SlidersHorizontal className="h-3.5 w-3.5" />}
                label={zh ? '编辑备注 / WoL' : 'Note & WoL'}
                onClick={() => {
                  setOpenMenuId(null);
                  onOpenRecentDetail(item);
                }}
              />
              {item.wolMac && (
                <MenuItem
                  icon={<Power className="h-3.5 w-3.5 text-sky-400" />}
                  label={zh ? '发送 WoL 唤醒' : 'Send WoL'}
                  onClick={() => {
                    setOpenMenuId(null);
                    postCommand({ type: 'wakeRecent', key: item.key });
                  }}
                />
              )}
              <div className="my-1 border-t border-white/[0.06]" />
              <MenuItem
                icon={<Trash2 className="h-3.5 w-3.5" />}
                label={zh ? '移除记录' : 'Remove'}
                danger
                onClick={() => {
                  setOpenMenuId(null);
                  postCommand({ type: 'removeRecent', key: item.key });
                }}
              />
            </ActionMenu>

            <button
              type="button"
              onClick={() => postCommand({ type: 'connectRecent', key: item.key })}
              className="primary-cta inline-flex items-center gap-1.5 rounded-xl px-4 py-1.5 text-xs font-medium text-white cursor-pointer"
            >
              <span>{zh ? '进入桌面' : 'Connect'}</span>
              <ArrowRight className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    );
  };

  return (
    <div className="space-y-6 pb-8 animate-fade-up">
      {/* Page Header */}
      <div className="flex items-end justify-between gap-4 flex-wrap">
        <div>
          <h1 className="text-[22px] font-semibold tracking-[-0.025em] text-white">
            {signedIn ? (zh ? '我的设备' : 'My Devices') : zh ? '远程连接' : 'Remote Connect'}
          </h1>
          <p className="mt-1 text-[13px] text-zinc-400">
            {signedIn
              ? mergedCloud.length > 0
                ? zh
                  ? `${onlineCloud.length} 台在线 · 共 ${mergedCloud.length} 台远控设备，双击卡片即可进入桌面`
                  : `${onlineCloud.length} online · ${mergedCloud.length} devices · Double-click any card to connect`
                : zh
                  ? '在目标电脑登录同一账号后，设备会自动出现在这里'
                  : 'Sign in on another computer with this account to see it here'
              : zh
                ? '直连 IP:端口 / 设备 ID，或登录服务器同步设备'
                : 'Direct IP:port / Device ID, or sign in to sync devices'}
          </p>
        </div>

        <div className="flex items-center gap-2 flex-wrap">
          {showSearch && (
            <div className="relative w-48">
              <Search className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-zinc-500" />
              <input
                type="text"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={zh ? '搜索设备或备注…' : 'Search devices…'}
                className="w-full rounded-xl border border-white/[0.08] bg-white/[0.03] pl-8 pr-2.5 py-1.5 text-xs text-zinc-200 placeholder:text-zinc-500 focus:border-indigo-400/45 focus:bg-white/[0.05] focus:outline-none transition"
              />
            </div>
          )}

          {signedIn && (
            <button
              type="button"
              onClick={onOpenQuickConnect}
              className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.09] bg-white/[0.04] px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-white/[0.09] hover:border-white/[0.15] transition cursor-pointer"
            >
              <Zap className="h-3.5 w-3.5 text-indigo-400" />
              <span>{zh ? '直连 / 协助' : 'Direct / Assist'}</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => postCommand({ type: 'scanLan' })}
            disabled={state.lan.scanning}
            className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.08] bg-white/[0.035] px-3 py-1.5 text-xs font-medium text-zinc-300 hover:bg-white/[0.08] hover:text-white transition cursor-pointer disabled:opacity-55"
          >
            <Radar
              className={`h-3.5 w-3.5 text-sky-400 ${state.lan.scanning ? 'animate-spin' : ''}`}
            />
            <span>{state.lan.scanning ? (zh ? '扫描中' : 'Scanning') : zh ? '局域网' : 'LAN'}</span>
            {externalLan.length > 0 && (
              <span className="rounded-full bg-sky-500/20 px-1.5 text-[10px] font-mono-num text-sky-300">
                {externalLan.length}
              </span>
            )}
          </button>

          {signedIn ? (
            <button
              type="button"
              onClick={() => postCommand({ type: 'refreshServerDevices' })}
              disabled={state.server.devicesLoading}
              className="inline-flex items-center justify-center rounded-xl border border-white/[0.08] bg-white/[0.035] p-1.5 text-zinc-300 hover:bg-white/[0.08] hover:text-white transition cursor-pointer disabled:opacity-55"
              title={zh ? '同步设备状态' : 'Refresh devices'}
            >
              <RefreshCw
                className={`h-3.5 w-3.5 text-indigo-400 ${
                  state.server.devicesLoading ? 'animate-spin' : ''
                }`}
              />
            </button>
          ) : (
            <button
              type="button"
              onClick={onOpenServerModal}
              className="inline-flex items-center gap-1.5 rounded-xl border border-indigo-400/25 bg-indigo-500/12 px-3 py-1.5 text-xs font-medium text-indigo-200 hover:bg-indigo-500/20 transition cursor-pointer"
            >
              <Server className="h-3.5 w-3.5" />
              <span>{zh ? '登录服务器' : 'Sign In'}</span>
            </button>
          )}
        </div>
      </div>

      {/* Logged-out ONLY: Streamlined Direct / Assist Connect Dock with UU-style History Dropdown */}
      {!signedIn && (
        <form onSubmit={submitDirect} className="obsidian-card rounded-2xl p-4 relative">
          <div className="space-y-3">
            <div className="flex items-center gap-2.5">
              <div ref={dropdownRef} className="relative flex-1">
                <div className="flex items-center rounded-xl border border-white/[0.09] bg-[#0B0D14]/90 px-3.5 py-2.5 focus-within:border-indigo-400/55 focus-within:shadow-[0_0_0_3px_rgba(99,102,241,0.14)] transition">
                  <Zap className="h-4 w-4 text-indigo-400 shrink-0 mr-2.5" />
                  <input
                    type="text"
                    value={address}
                    onChange={(e) => setAddress(e.target.value)}
                    placeholder={
                      zh
                        ? '输入 IP:端口 (如 203.0.113.10:28890)、设备 ID 或协助短号…'
                        : 'Enter IP:port, Device ID, or assist code…'
                    }
                    className="w-full bg-transparent text-[13.5px] font-mono-num text-white placeholder:font-sans placeholder:text-zinc-500 focus:outline-none"
                  />
                  {detected && (
                    <span
                      className={`ml-2 shrink-0 rounded-md border px-2 py-0.5 text-[10.5px] font-medium ${detected.tone}`}
                    >
                      {detected.label}
                    </span>
                  )}
                  {state.recents.length > 0 && (
                    <button
                      type="button"
                      onClick={() => setDropdownOpen((v) => !v)}
                      className="ml-1.5 rounded-lg p-1 text-zinc-400 hover:bg-white/[0.07] hover:text-white transition cursor-pointer"
                      title={zh ? '从最近连接选择' : 'Recent targets'}
                    >
                      <ChevronDown
                        className={`h-4 w-4 transition-transform ${dropdownOpen ? 'rotate-180' : ''}`}
                      />
                    </button>
                  )}
                </div>

                {dropdownOpen && state.recents.length > 0 && (
                  <div className="animate-modal-in absolute left-0 right-0 top-12 z-30 rounded-2xl border border-white/[0.12] bg-[#141722]/98 p-1.5 shadow-[0_20px_50px_rgba(0,0,0,0.75)] backdrop-blur-xl max-h-56 overflow-y-auto">
                    {state.recents.slice(0, 6).map((rec) => {
                      const label = rec.remark.trim() || rec.hostName.trim() || rec.address;
                      return (
                        <button
                          key={rec.key}
                          type="button"
                          onClick={() => {
                            setAddress(rec.address);
                            setDropdownOpen(false);
                          }}
                          className="w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-left hover:bg-white/[0.07] transition cursor-pointer"
                        >
                          <div className="min-w-0">
                            <div className="truncate text-xs font-medium text-white">{label}</div>
                            <div className="truncate text-[11px] font-mono-num text-zinc-400">
                              {rec.address}
                            </div>
                          </div>
                          {rec.lastConnectedLabel && (
                            <span className="shrink-0 text-[10.5px] text-zinc-500">
                              {rec.lastConnectedLabel}
                            </span>
                          )}
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>

              {authMode === 'code' && (
                <input
                  type="text"
                  value={code}
                  onChange={(e) => setCode(e.target.value)}
                  placeholder={zh ? '访问码' : 'Code'}
                  className="w-32 rounded-xl border border-white/[0.09] bg-[#0B0D14]/90 px-3 py-2.5 text-[13px] font-mono-num text-white placeholder:font-sans placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none transition"
                />
              )}

              <button
                type="submit"
                disabled={!address.trim()}
                className="primary-cta inline-flex items-center gap-1.5 rounded-xl px-4.5 py-2.5 text-[13px] font-medium text-white cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed shrink-0"
              >
                <span>{zh ? '连接' : 'Connect'}</span>
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            </div>

            <div className="flex items-center justify-between gap-2 flex-wrap">
              <div className="flex items-center gap-1.5">
                {(
                  [
                    { id: 'auto', label: zh ? '受信任免密' : 'Trusted' },
                    { id: 'code', label: zh ? '使用访问码' : 'Access Code' },
                    { id: 'ask', label: zh ? '请对方确认' : 'Ask Approval' },
                  ] as const
                ).map((opt) => (
                  <button
                    key={opt.id}
                    type="button"
                    onClick={() => setAuthMode(opt.id)}
                    className={`rounded-lg border px-2.5 py-1 text-[11px] font-medium transition cursor-pointer ${
                      authMode === opt.id
                        ? 'border-indigo-400/35 bg-indigo-500/16 text-indigo-200'
                        : 'border-white/[0.06] bg-white/[0.025] text-zinc-400 hover:text-zinc-200'
                    }`}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
              <button
                type="button"
                onClick={onOpenServerModal}
                className="text-xs text-indigo-300/90 hover:text-indigo-200 transition cursor-pointer"
              >
                {zh ? '登录账号免输 IP 一键远控 →' : 'Sign in for 1-click cloud access →'}
              </button>
            </div>
          </div>
        </form>
      )}

      {/* Server Error Banner */}
      {state.server.devicesError && (
        <div className="rounded-xl border border-amber-400/25 bg-amber-500/10 px-4 py-2.5 text-xs text-amber-200 flex items-center justify-between gap-3">
          <span>{state.server.devicesError}</span>
          <button
            type="button"
            onClick={() => postCommand({ type: 'refreshServerDevices' })}
            className="rounded-lg bg-amber-400/15 px-2.5 py-1 font-medium hover:bg-amber-400/25 transition cursor-pointer"
          >
            {zh ? '重试' : 'Retry'}
          </button>
        </div>
      )}

      {/* Signed-in Hero: Online Cloud Devices */}
      {signedIn && (
        <>
          {onlineCloud.length > 0 && (
            <section className="space-y-3">
              <div className="flex items-center gap-2">
                <StatusDot tone="emerald" />
                <span className="text-xs font-semibold tracking-wide text-zinc-300">
                  {zh ? '在线可连接' : 'Online Now'}
                </span>
                <span className="font-mono-num text-[11px] text-zinc-500">{onlineCloud.length}</span>
              </div>
              <div className="grid grid-cols-1 lg:grid-cols-2 gap-3.5">
                {onlineCloud.map(renderCloudCard)}
              </div>
            </section>
          )}

          {offlineCloud.length > 0 && (
            <section className="space-y-3">
              <button
                type="button"
                onClick={() => setShowOffline((v) => !v)}
                className="flex items-center gap-1.5 text-xs font-semibold tracking-wide text-zinc-500 hover:text-zinc-300 transition cursor-pointer"
              >
                {showOffline ? (
                  <ChevronDown className="h-3.5 w-3.5" />
                ) : (
                  <ChevronRight className="h-3.5 w-3.5" />
                )}
                <span>{zh ? '离线设备' : 'Offline Devices'}</span>
                <span className="font-mono-num text-[11px] text-zinc-600">
                  {offlineCloud.length}
                </span>
              </button>
              {showOffline && (
                <div className="grid grid-cols-1 lg:grid-cols-2 gap-3.5">
                  {offlineCloud.map(renderCloudCard)}
                </div>
              )}
            </section>
          )}

          {mergedCloud.length === 0 && !state.server.devicesLoading && (
            <div className="obsidian-card rounded-2xl p-9 text-center space-y-3">
              <Sparkles className="mx-auto h-6 w-6 text-indigo-400/80" />
              <div>
                <p className="text-sm font-medium text-zinc-200">
                  {q
                    ? zh
                      ? '没有匹配的设备'
                      : 'No matching devices'
                    : zh
                      ? '当前账号下还没有其他远控设备'
                      : 'No other devices under this account yet'}
                </p>
                <p className="mt-1 text-xs text-zinc-500">
                  {q
                    ? zh
                      ? '试试清空搜索词，或使用右上角「直连 / 协助」连接新地址'
                      : 'Try clearing the search query or use Direct / Assist'
                    : zh
                      ? '在你的 Windows 或另一台 Mac 上登录同一账号，或点击「直连 / 协助」临时连接'
                      : 'Sign in on your Windows PC or another Mac, or use Direct / Assist'}
                </p>
              </div>
              {!q && (
                <div className="flex items-center justify-center gap-2 pt-1">
                  <button
                    type="button"
                    onClick={onOpenQuickConnect}
                    className="primary-cta inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-medium text-white cursor-pointer"
                  >
                    <Zap className="h-3.5 w-3.5" />
                    <span>{zh ? '直连或远程协助' : 'Direct / Assist'}</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => postCommand({ type: 'scanLan' })}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.09] bg-white/[0.04] px-3.5 py-2 text-xs text-zinc-200 hover:bg-white/[0.08] cursor-pointer"
                  >
                    <Radar className="h-3.5 w-3.5 text-sky-400" />
                    <span>{zh ? '扫描局域网' : 'Scan LAN'}</span>
                  </button>
                </div>
              )}
            </div>
          )}
        </>
      )}

      {/* Nearby LAN Devices (only external / non-duplicated ones) */}
      {externalLan.length > 0 && (
        <section className="space-y-3">
          <div className="flex items-center gap-2">
            <Wifi className="h-3.5 w-3.5 text-sky-400" />
            <span className="text-xs font-semibold tracking-wide text-zinc-400">
              {zh ? '局域网发现' : 'Nearby LAN'}
            </span>
            <span className="font-mono-num text-[11px] text-zinc-500">{externalLan.length}</span>
          </div>
          <div className="grid grid-cols-1 lg:grid-cols-2 gap-3.5">
            {externalLan.map((host) => (
              <div
                key={host.address}
                onDoubleClick={() =>
                  postCommand({
                    type: 'connectLan',
                    address: host.address,
                    deviceId: host.deviceId,
                  })
                }
                className="obsidian-card-interactive rounded-2xl p-4 flex items-center justify-between gap-3 select-none"
              >
                <div className="flex items-center gap-3 min-w-0">
                  <PlatformBadge platform={host.platform} online />
                  <div className="min-w-0">
                    <div className="truncate text-[14.5px] font-semibold text-white">
                      {host.name}
                    </div>
                    <div className="mt-0.5 text-[11.5px] text-zinc-400 font-mono-num truncate">
                      {host.address} · {host.formattedId}
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() =>
                    postCommand({
                      type: 'connectLan',
                      address: host.address,
                      deviceId: host.deviceId,
                    })
                  }
                  className="primary-cta inline-flex items-center gap-1.5 rounded-xl px-3.5 py-1.5 text-xs font-medium text-white cursor-pointer shrink-0"
                >
                  <span>{zh ? '直连' : 'Connect'}</span>
                  <ArrowRight className="h-3 w-3" />
                </button>
              </div>
            ))}
          </div>
        </section>
      )}

      {/* External / Unbound Recent Devices (or Recent Devices when logged out) */}
      {externalRecents.length > 0 && (
        <section className="space-y-3">
          <div className="flex items-center gap-2">
            <span className="text-xs font-semibold tracking-wide text-zinc-400">
              {signedIn
                ? zh
                  ? '其他直连与协助设备'
                  : 'Other Direct & Assist Devices'
                : zh
                  ? '最近连接'
                  : 'Recent Devices'}
            </span>
            <span className="font-mono-num text-[11px] text-zinc-500">
              {externalRecents.length}
            </span>
          </div>
          <div className="grid grid-cols-1 lg:grid-cols-2 gap-3.5">
            {externalRecents.map(renderRecentCard)}
          </div>
        </section>
      )}

      {!signedIn && externalRecents.length === 0 && externalLan.length === 0 && (
        <div className="obsidian-card rounded-2xl p-8 text-center text-xs text-zinc-500">
          {zh
            ? '暂无最近连接设备。在上方输入目标 IP:端口或设备 ID，或点击右上角「局域网」扫描附近主机。'
            : 'No recent devices yet. Enter an IP:port or Device ID above, or scan your LAN.'}
        </div>
      )}

      {/* Quiet "This Mac" status bar (instead of putting yourself in the remote-control grid) */}
      {state.localDevice && (
        <div className="rounded-2xl border border-white/[0.055] bg-white/[0.02] px-4 py-3 flex items-center justify-between gap-3 flex-wrap">
          <div className="flex items-center gap-3 min-w-0">
            <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl border border-white/[0.08] bg-white/[0.03] text-zinc-400">
              <Laptop className="h-4 w-4" />
            </div>
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <span className="truncate text-xs font-semibold text-zinc-200">
                  {state.localDevice.name}
                </span>
                <span className="rounded-md bg-white/[0.07] px-1.5 py-0.5 text-[10px] font-medium text-zinc-400">
                  {zh ? '本机' : 'This Mac'}
                </span>
                <span className="inline-flex items-center gap-1 text-[11px] text-zinc-400">
                  <StatusDot
                    tone={
                      state.host.connected
                        ? 'emerald'
                        : state.host.running
                          ? 'indigo'
                          : 'zinc'
                    }
                    pulse={state.host.running}
                  />
                  <span>
                    {state.host.connected
                      ? zh
                        ? '正在被控'
                        : 'Controlled'
                      : state.host.running
                        ? zh
                          ? '允许被控'
                          : 'Host Ready'
                        : zh
                          ? '被控未开启'
                          : 'Host Off'}
                  </span>
                </span>
              </div>
              <div className="mt-0.5 text-[11px] font-mono-num text-zinc-500 truncate">
                ID {state.localDevice.formattedId}
              </div>
            </div>
          </div>

          <button
            type="button"
            onClick={onGoHost}
            className="inline-flex items-center gap-1 rounded-xl border border-white/[0.07] bg-white/[0.03] px-3 py-1.5 text-xs text-zinc-300 hover:bg-white/[0.08] hover:text-white transition cursor-pointer shrink-0"
          >
            <span>{zh ? '管理本机被控' : 'Host Settings'}</span>
            <ChevronRight className="h-3.5 w-3.5 text-zinc-500" />
          </button>
        </div>
      )}
    </div>
  );
}
