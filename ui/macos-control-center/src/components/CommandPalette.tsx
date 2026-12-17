import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowRight,
  Clock,
  Monitor,
  Radar,
  Search,
  Settings,
  Shield,
  Zap,
} from 'lucide-react';
import { WebState, postCommand } from '../types';

export function CommandPalette({
  open,
  onClose,
  state,
  onNavigate,
}: {
  open: boolean;
  onClose: () => void;
  state: WebState;
  onNavigate: (page: 'devices' | 'host' | 'records' | 'settings') => void;
}) {
  const zh = state.effectiveLang === 'zh';
  const [query, setQuery] = useState('');
  const [selected, setSelected] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setQuery('');
      setSelected(0);
      setTimeout(() => inputRef.current?.focus(), 10);
    }
  }, [open]);

  const items = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list: Array<{
      id: string;
      label: string;
      sub: string;
      badge?: string;
      icon: React.ReactNode;
      run: () => void;
    }> = [];

    if (query.trim().length >= 4) {
      list.push({
        id: 'quick-connect',
        label: `${zh ? '直连或协助' : 'Connect to'} "${query.trim()}"`,
        sub: zh ? '按回车立即发起连接' : 'Press Enter to connect immediately',
        badge: 'Enter',
        icon: <Zap className="h-4 w-4 text-indigo-400" />,
        run: () => {
          postCommand({ type: 'quickConnect', address: query.trim(), code: '', ask: false });
          onClose();
        },
      });
    }

    const localId = state.localDevice?.deviceId || '';
    for (const dev of [...state.serverDevices, ...state.sharedDevices]) {
      if (localId && dev.deviceId === localId) continue;
      if (
        !q ||
        dev.alias.toLowerCase().includes(q) ||
        dev.deviceId.toLowerCase().includes(q)
      ) {
        list.push({
          id: `dev-${dev.deviceId}`,
          label: dev.alias || dev.formattedId,
          sub: `${dev.formattedId} · ${dev.statusLabel}`,
          badge: dev.online ? (zh ? '在线' : 'Online') : zh ? '离线' : 'Offline',
          icon: <Monitor className="h-4 w-4 text-sky-400" />,
          run: () => {
            postCommand({ type: 'connectServerDevice', deviceId: dev.deviceId });
            onClose();
          },
        });
      }
    }

    for (const rec of state.recents.slice(0, 6)) {
      const name = rec.remark || rec.hostName || rec.address;
      if (!q || name.toLowerCase().includes(q) || rec.address.toLowerCase().includes(q)) {
        list.push({
          id: `rec-${rec.key}`,
          label: name,
          sub: rec.address,
          badge: zh ? '最近' : 'Recent',
          icon: <Clock className="h-4 w-4 text-zinc-400" />,
          run: () => {
            postCommand({ type: 'connectRecent', key: rec.key });
            onClose();
          },
        });
      }
    }

    const actions = [
      {
        id: 'act-scan',
        label: zh ? '扫描局域网设备' : 'Scan LAN Devices',
        sub: zh ? '发现同一网络下的 Farwing 主机' : 'Discover Farwing hosts on local network',
        icon: <Radar className="h-4 w-4 text-sky-400" />,
        run: () => {
          postCommand({ type: 'scanLan' });
          onNavigate('devices');
          onClose();
        },
      },
      {
        id: 'act-host',
        label: state.host.running
          ? zh
            ? '关闭本机被控服务'
            : 'Stop Local Host'
          : zh
            ? '开启本机被控服务'
            : 'Start Local Host',
        sub: zh ? '切换本机远程接入状态' : 'Toggle incoming remote access',
        icon: <Shield className="h-4 w-4 text-emerald-400" />,
        run: () => {
          postCommand({ type: 'toggleHost', enable: !state.host.running });
          onClose();
        },
      },
      {
        id: 'act-settings',
        label: zh ? '打开偏好设置' : 'Open Settings',
        sub: zh ? '服务器、编解码、诊断与日志' : 'Server, codecs, diagnostics',
        icon: <Settings className="h-4 w-4 text-zinc-400" />,
        run: () => {
          onNavigate('settings');
          onClose();
        },
      },
    ];
    for (const a of actions) {
      if (!q || a.label.toLowerCase().includes(q) || a.sub.toLowerCase().includes(q)) {
        list.push(a);
      }
    }
    return list;
  }, [query, state, zh, onClose, onNavigate]);

  useEffect(() => {
    setSelected(0);
  }, [query]);

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center pt-[14vh] bg-black/65 backdrop-blur-md px-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="animate-modal-in w-full max-w-xl rounded-2xl border border-white/[0.12] bg-[#12141E]/96 shadow-[0_28px_90px_rgba(0,0,0,0.8),inset_0_1px_0_rgba(255,255,255,0.09)] overflow-hidden">
        <div className="flex items-center gap-3 border-b border-white/[0.07] px-4 py-3.5">
          <Search className="h-4.5 w-4.5 text-indigo-400 shrink-0" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') onClose();
              if (e.key === 'ArrowDown') {
                e.preventDefault();
                setSelected((s) => Math.min(items.length - 1, s + 1));
              }
              if (e.key === 'ArrowUp') {
                e.preventDefault();
                setSelected((s) => Math.max(0, s - 1));
              }
              if (e.key === 'Enter' && items[selected]) {
                e.preventDefault();
                items[selected].run();
              }
            }}
            placeholder={
              zh
                ? '输入 IP:端口 / 设备 ID 快速连接，或搜索命令…'
                : 'Type IP:port or Device ID to connect, or search commands…'
            }
            className="w-full bg-transparent text-sm text-white placeholder:text-zinc-500 focus:outline-none"
          />
          <kbd className="rounded-md border border-white/[0.1] bg-white/[0.05] px-1.5 py-0.5 text-[10px] font-mono-num text-zinc-400">
            ESC
          </kbd>
        </div>

        <div className="max-h-80 overflow-y-auto p-2 space-y-0.5">
          {items.map((item, i) => (
            <button
              key={item.id}
              type="button"
              onMouseEnter={() => setSelected(i)}
              onClick={item.run}
              className={`w-full flex items-center justify-between gap-3 rounded-xl px-3 py-2.5 text-left transition cursor-pointer ${
                i === selected ? 'bg-indigo-500/20 text-white' : 'text-zinc-300 hover:bg-white/[0.04]'
              }`}
            >
              <div className="flex items-center gap-3 min-w-0">
                {item.icon}
                <div className="min-w-0">
                  <div className="truncate text-[13px] font-medium">{item.label}</div>
                  <div className="truncate text-[11px] text-zinc-400 font-mono-num">{item.sub}</div>
                </div>
              </div>
              <div className="flex items-center gap-2 shrink-0">
                {item.badge && (
                  <span className="rounded-md border border-white/[0.08] bg-white/[0.05] px-1.5 py-0.5 text-[10px] text-zinc-300">
                    {item.badge}
                  </span>
                )}
                <ArrowRight className="h-3.5 w-3.5 text-zinc-500" />
              </div>
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
