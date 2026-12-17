import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowRight,
  Check,
  Clock,
  KeyRound,
  Power,
  Radar,
  ShieldCheck,
  Trash2,
  Zap,
} from 'lucide-react';
import { WebRecent, WebServerDevice, WebState, postCommand } from '../types';
import { Modal, PlatformBadge, Switch } from './Primitives';

export function detectTargetKind(
  raw: string,
  zh: boolean,
): { label: string; tone: string } | null {
  const s = raw.trim();
  if (!s) return null;
  if (/^\d{1,3}(\.\d{1,3}){3}(:\d+)?$/.test(s) || s.includes(':')) {
    return {
      label: zh ? '直连地址' : 'Direct IP',
      tone: 'bg-sky-500/15 text-sky-300 border-sky-400/25',
    };
  }
  const compact = s.replace(/[\s-]/g, '');
  if (/^[a-z2-7]{16}$/i.test(compact)) {
    return {
      label: zh ? '设备 ID' : 'Device ID',
      tone: 'bg-indigo-500/15 text-indigo-300 border-indigo-400/25',
    };
  }
  if (/^\d{6,12}$/.test(compact)) {
    return {
      label: zh ? '协助短号' : 'Short ID',
      tone: 'bg-emerald-500/15 text-emerald-300 border-emerald-400/25',
    };
  }
  return {
    label: zh ? '域名 / 地址' : 'Host',
    tone: 'bg-zinc-500/15 text-zinc-300 border-zinc-400/20',
  };
}

export function QuickConnectModal({
  open,
  onClose,
  state,
}: {
  open: boolean;
  onClose: () => void;
  state: WebState;
}) {
  const zh = state.effectiveLang === 'zh';
  const [address, setAddress] = useState('');
  const [code, setCode] = useState('');
  const [authMode, setAuthMode] = useState<'auto' | 'code' | 'ask'>('auto');
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setAddress('');
      setCode('');
      setAuthMode('auto');
      setTimeout(() => inputRef.current?.focus(), 30);
    }
  }, [open]);

  const detected = useMemo(() => detectTargetKind(address, zh), [address, zh]);

  // Prefer direct & assist recents first, then other recent targets
  const recentTargets = useMemo(() => {
    const nonServer = state.recents.filter((r) => !r.key.startsWith('server:'));
    return nonServer.slice(0, 6);
  }, [state.recents]);

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const target = address.trim();
    if (!target) return;
    postCommand({
      type: 'quickConnect',
      address: target,
      code: authMode === 'code' ? code.trim() : '',
      ask: authMode === 'ask',
    });
    onClose();
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={zh ? '直连或远程协助' : 'Direct Connect / Assist'}
      subtitle={
        zh
          ? '临时连接未绑定账号的电脑，输入对方 IP:端口、设备 ID 或协助短号'
          : 'Connect to an unlisted computer by IP:port, Device ID, or assist code'
      }
      widthClass="max-w-lg"
    >
      <div className="space-y-4">
        <form onSubmit={submit} className="space-y-3">
          <div className="relative flex items-center rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3.5 py-2.5 focus-within:border-indigo-400/60 focus-within:shadow-[0_0_0_3px_rgba(99,102,241,0.14)] transition">
            <Zap className="h-4 w-4 text-indigo-400 shrink-0 mr-2.5" />
            <input
              ref={inputRef}
              type="text"
              value={address}
              onChange={(e) => setAddress(e.target.value)}
              placeholder={
                zh
                  ? '例如 203.0.113.10:28890、设备 ID 或 9 位协助短号'
                  : 'e.g. 203.0.113.10:28890, Device ID, or short code'
              }
              className="w-full bg-transparent text-[13px] font-mono-num text-white placeholder:font-sans placeholder:text-zinc-500 focus:outline-none"
            />
            {detected && (
              <span
                className={`ml-2 shrink-0 rounded-md border px-2 py-0.5 text-[10.5px] font-medium ${detected.tone}`}
              >
                {detected.label}
              </span>
            )}
          </div>

          <div className="flex items-center justify-between gap-2 flex-wrap">
            <div className="flex items-center gap-1.5">
              {(
                [
                  { id: 'auto', label: zh ? '免密 / 受信任' : 'Trusted' },
                  { id: 'code', label: zh ? '使用访问码' : 'Access Code' },
                  { id: 'ask', label: zh ? '请对方确认' : 'Ask Approval' },
                ] as const
              ).map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => setAuthMode(opt.id)}
                  className={`rounded-lg border px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer ${
                    authMode === opt.id
                      ? 'border-indigo-400/35 bg-indigo-500/18 text-indigo-200'
                      : 'border-white/[0.07] bg-white/[0.03] text-zinc-400 hover:text-zinc-200'
                  }`}
                >
                  {opt.label}
                </button>
              ))}
            </div>

            {authMode === 'code' && (
              <input
                type="text"
                value={code}
                onChange={(e) => setCode(e.target.value)}
                placeholder={zh ? '输入访问码' : 'Access code'}
                className="w-36 rounded-lg border border-white/[0.1] bg-[#0A0C12] px-2.5 py-1 text-xs font-mono-num text-white placeholder:font-sans placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
              />
            )}
          </div>

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={onClose}
              className="rounded-xl px-3.5 py-2 text-xs text-zinc-400 hover:text-white cursor-pointer"
            >
              {zh ? '取消' : 'Cancel'}
            </button>
            <button
              type="submit"
              disabled={!address.trim()}
              className="primary-cta inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-medium text-white cursor-pointer disabled:opacity-40"
            >
              <span>{zh ? '立即连接' : 'Connect'}</span>
              <ArrowRight className="h-3.5 w-3.5" />
            </button>
          </div>
        </form>

        {recentTargets.length > 0 && (
          <div className="pt-3 border-t border-white/[0.06] space-y-2">
            <div className="flex items-center gap-1.5 text-[11px] font-medium text-zinc-500">
              <Clock className="h-3 w-3" />
              <span>{zh ? '最近直连与协助记录' : 'Recent direct & assist targets'}</span>
            </div>
            <div className="space-y-1 max-h-48 overflow-y-auto">
              {recentTargets.map((rec) => {
                const title = rec.remark.trim() || rec.hostName.trim() || rec.address;
                return (
                  <div
                    key={rec.key}
                    className="group flex items-center justify-between gap-2 rounded-xl border border-transparent bg-white/[0.025] px-3 py-2 hover:border-white/[0.08] hover:bg-white/[0.05] transition"
                  >
                    <button
                      type="button"
                      onClick={() => {
                        postCommand({ type: 'connectRecent', key: rec.key });
                        onClose();
                      }}
                      className="flex items-center gap-2.5 min-w-0 flex-1 text-left cursor-pointer"
                    >
                      <PlatformBadge platform={rec.platform || 'windows'} online />
                      <div className="min-w-0">
                        <div className="truncate text-xs font-medium text-white">{title}</div>
                        <div className="truncate text-[11px] font-mono-num text-zinc-400">
                          {rec.address}
                          {rec.lastConnectedLabel ? ` · ${rec.lastConnectedLabel}` : ''}
                        </div>
                      </div>
                    </button>
                    <div className="flex items-center gap-1 shrink-0">
                      <button
                        type="button"
                        onClick={() => setAddress(rec.address)}
                        className="rounded-lg px-2 py-1 text-[11px] text-zinc-400 hover:bg-white/[0.08] hover:text-white cursor-pointer"
                        title={zh ? '填入地址' : 'Fill'}
                      >
                        {zh ? '填入' : 'Fill'}
                      </button>
                      <button
                        type="button"
                        onClick={() => postCommand({ type: 'removeRecent', key: rec.key })}
                        className="rounded-lg p-1 text-zinc-500 opacity-0 group-hover:opacity-100 hover:bg-rose-500/15 hover:text-rose-300 transition cursor-pointer"
                        title={zh ? '移除' : 'Remove'}
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </div>
    </Modal>
  );
}

export function ServerModal({
  open,
  onClose,
  state,
}: {
  open: boolean;
  onClose: () => void;
  state: WebState;
}) {
  const zh = state.effectiveLang === 'zh';
  const [address, setAddress] = useState(state.server.origin || '');
  const [fingerprint, setFingerprint] = useState(state.server.fingerprint || '');
  const [username, setUsername] = useState(state.account?.username || '');
  const [password, setPassword] = useState('');

  useEffect(() => {
    if (open) {
      setAddress(state.server.origin || '');
      setFingerprint(state.server.fingerprint || '');
      setPassword('');
    }
  }, [open]);

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={zh ? '连接自建服务器与账号' : 'Server & Account'}
      subtitle={
        zh
          ? '支持 HTTPS 自签证书指纹固定（无需公网域名）'
          : 'Supports self-signed HTTPS certificate SHA-256 pinning'
      }
      widthClass="max-w-lg"
    >
      <div className="space-y-4">
        <div className="space-y-2">
          <label className="block text-xs font-medium text-zinc-300">
            {zh ? '服务器地址' : 'Server URL'}
          </label>
          <div className="flex gap-2">
            <input
              type="text"
              value={address}
              onChange={(e) => setAddress(e.target.value)}
              placeholder="https://remote.example.com:8443"
              className="flex-1 rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs font-mono-num text-white placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
            />
            <button
              type="button"
              disabled={!address.trim() || state.server.busy}
              onClick={() => postCommand({ type: 'probeServer', address: address.trim() })}
              className="rounded-xl border border-white/[0.1] bg-white/[0.06] px-3 py-2 text-xs font-medium text-zinc-200 hover:bg-white/[0.12] disabled:opacity-45 cursor-pointer shrink-0"
            >
              {zh ? '探测证书' : 'Probe TLS'}
            </button>
          </div>
        </div>

        {state.server.probeOutput && (
          <div className="rounded-xl border border-white/[0.08] bg-[#0A0C12] p-3 space-y-2">
            <div className="text-[11.5px] text-zinc-300 whitespace-pre-wrap">
              {state.server.probeOutput}
            </div>
            {state.server.probeSha256 && (
              <div className="flex items-center justify-between gap-2 pt-2 border-t border-white/[0.06]">
                <span className="font-mono-num text-[10.5px] text-indigo-300 truncate">
                  {state.server.probeSha256}
                </span>
                <button
                  type="button"
                  onClick={() => setFingerprint(state.server.probeSha256 || '')}
                  className="shrink-0 inline-flex items-center gap-1 rounded-lg bg-indigo-500/20 px-2.5 py-1 text-[11px] font-medium text-indigo-200 hover:bg-indigo-500/30 cursor-pointer"
                >
                  <Check className="h-3 w-3" />
                  <span>{zh ? '采用此指纹' : 'Use pin'}</span>
                </button>
              </div>
            )}
          </div>
        )}

        <div className="space-y-1.5">
          <label className="block text-xs font-medium text-zinc-300">
            {zh ? 'SHA-256 证书指纹（自签证书必填）' : 'SHA-256 Fingerprint (optional)'}
          </label>
          <input
            type="text"
            value={fingerprint}
            onChange={(e) => setFingerprint(e.target.value)}
            placeholder={zh ? '64 位十六进制指纹，可点上方探测自动填入' : '64-char hex fingerprint'}
            className="w-full rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs font-mono-num text-white placeholder:font-sans placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
          />
        </div>

        <div className="grid grid-cols-2 gap-3 pt-2 border-t border-white/[0.06]">
          <div className="space-y-1.5">
            <label className="block text-xs font-medium text-zinc-300">
              {zh ? '用户名' : 'Username'}
            </label>
            <input
              type="text"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              placeholder={zh ? '登录用户名' : 'Username'}
              className="w-full rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs text-white placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
            />
          </div>
          <div className="space-y-1.5">
            <label className="block text-xs font-medium text-zinc-300">
              {zh ? '密码' : 'Password'}
            </label>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="••••••••"
              className="w-full rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs text-white placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
            />
          </div>
        </div>

        <div className="flex items-center justify-between pt-2">
          <button
            type="button"
            disabled={!address.trim() || state.server.busy}
            onClick={() => {
              postCommand({
                type: 'saveServer',
                address: address.trim(),
                fingerprint: fingerprint.trim(),
                signIn: false,
              });
            }}
            className="rounded-xl border border-white/[0.1] bg-white/[0.05] px-3.5 py-2 text-xs font-medium text-zinc-200 hover:bg-white/[0.1] disabled:opacity-40 cursor-pointer"
          >
            {zh ? '仅保存服务器' : 'Save Server Only'}
          </button>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-xl px-3.5 py-2 text-xs text-zinc-400 hover:text-white cursor-pointer"
            >
              {zh ? '取消' : 'Cancel'}
            </button>
            <button
              type="button"
              disabled={!address.trim() || !username.trim() || !password || state.server.busy}
              onClick={() => {
                postCommand({
                  type: 'saveServer',
                  address: address.trim(),
                  fingerprint: fingerprint.trim(),
                  signIn: true,
                  username: username.trim(),
                  password,
                });
                onClose();
              }}
              className="primary-cta rounded-xl px-4 py-2 text-xs font-medium text-white cursor-pointer disabled:opacity-40"
            >
              {state.server.busy ? (zh ? '连接中…' : 'Signing in…') : zh ? '保存并登录' : 'Save & Sign In'}
            </button>
          </div>
        </div>
      </div>
    </Modal>
  );
}

export function UnlockModal({
  target,
  onClose,
  zh,
}: {
  target: { key: string; label: string; hasUnlock: boolean; autoUnlock: boolean } | null;
  onClose: () => void;
  zh: boolean;
}) {
  const [password, setPassword] = useState('');
  const [autoUnlock, setAutoUnlock] = useState(true);

  useEffect(() => {
    if (target) {
      setPassword('');
      setAutoUnlock(target.autoUnlock);
    }
  }, [target]);

  return (
    <Modal
      open={!!target}
      onClose={onClose}
      title={zh ? 'Windows 锁屏自动解锁' : 'Windows Auto-Unlock'}
      subtitle={target?.label}
    >
      {target && (
        <div className="space-y-4">
          <div className="rounded-xl border border-indigo-400/20 bg-indigo-500/10 px-3.5 py-2.5 text-xs text-indigo-200 flex items-start gap-2.5">
            <KeyRound className="h-4 w-4 shrink-0 mt-0.5 text-indigo-300" />
            <span>
              {zh
                ? '密码仅保存在本机 0600 权限本地保险库中，绝不上传服务器。连接处于锁屏的 Windows 时可自动发送 Ctrl+Alt+Del 并输入密码。'
                : 'Stored locally in a 0600 vault on this Mac only; never uploaded.'}
            </span>
          </div>

          <div className="space-y-1.5">
            <label className="block text-xs font-medium text-zinc-300">
              {zh ? 'Windows 登录密码' : 'Windows Password'}
            </label>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder={
                target.hasUnlock
                  ? zh
                    ? '留空则沿用已保存的密码'
                    : 'Leave blank to keep existing password'
                  : zh
                    ? '输入 Windows 账号登录密码'
                    : 'Enter Windows account password'
              }
              className="w-full rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs text-white placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
            />
          </div>

          <div className="flex items-center justify-between rounded-xl border border-white/[0.07] bg-white/[0.02] px-3.5 py-2.5">
            <span className="text-xs text-zinc-200">
              {zh ? '连入锁屏桌面时自动解锁' : 'Auto-unlock when connecting to lock screen'}
            </span>
            <Switch size="sm" checked={autoUnlock} onChange={setAutoUnlock} />
          </div>

          <div className="flex items-center justify-between pt-2">
            {target.hasUnlock ? (
              <button
                type="button"
                onClick={() => {
                  postCommand({ type: 'clearUnlockPassword', targetKey: target.key });
                  onClose();
                }}
                className="rounded-xl border border-rose-500/25 bg-rose-500/10 px-3 py-1.5 text-xs text-rose-300 hover:bg-rose-500/20 cursor-pointer"
              >
                {zh ? '清除已存密码' : 'Clear Saved'}
              </button>
            ) : (
              <span />
            )}
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onClose}
                className="rounded-xl px-3 py-1.5 text-xs text-zinc-400 hover:text-white cursor-pointer"
              >
                {zh ? '取消' : 'Cancel'}
              </button>
              <button
                type="button"
                disabled={!password && !target.hasUnlock}
                onClick={() => {
                  postCommand({
                    type: 'saveUnlockPassword',
                    targetKey: target.key,
                    password,
                    autoUnlock,
                  });
                  onClose();
                }}
                className="primary-cta rounded-xl px-4 py-1.5 text-xs font-medium text-white cursor-pointer disabled:opacity-40"
              >
                {zh ? '保存' : 'Save'}
              </button>
            </div>
          </div>
        </div>
      )}
    </Modal>
  );
}

export function RecentDetailModal({
  recent,
  onClose,
  zh,
}: {
  recent: WebRecent | null;
  onClose: () => void;
  zh: boolean;
}) {
  const [remark, setRemark] = useState('');
  const [wolMac, setWolMac] = useState('');
  const [wolIp, setWolIp] = useState('');
  const [wolPrefix, setWolPrefix] = useState(24);

  useEffect(() => {
    if (recent) {
      setRemark(recent.remark);
      setWolMac(recent.wolMac);
      setWolIp(recent.wolIp);
      setWolPrefix(recent.wolPrefix || 24);
    }
  }, [recent]);

  return (
    <Modal
      open={!!recent}
      onClose={onClose}
      title={recent?.remark || recent?.hostName || recent?.address || ''}
      subtitle={recent ? `${recent.address}${recent.formattedId ? ` · ${recent.formattedId}` : ''}` : ''}
    >
      {recent && (
        <div className="space-y-4">
          <div className="space-y-1.5">
            <label className="block text-xs font-medium text-zinc-300">
              {zh ? '设备备注名' : 'Nickname / Note'}
            </label>
            <input
              type="text"
              value={remark}
              onChange={(e) => setRemark(e.target.value)}
              placeholder={zh ? '如：公司台式机 / 香港云主机' : 'e.g. Office Desktop'}
              className="w-full rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs text-white placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
            />
          </div>

          <div className="space-y-2.5 pt-2 border-t border-white/[0.06]">
            <div className="text-xs font-medium text-zinc-300">Wake-on-LAN (WoL)</div>
            <div className="grid grid-cols-[1fr_110px_64px] gap-2">
              <input
                type="text"
                value={wolMac}
                onChange={(e) => setWolMac(e.target.value)}
                placeholder="AA:BB:CC:DD:EE:FF"
                className="rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs font-mono-num text-white placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
              />
              <input
                type="text"
                value={wolIp}
                onChange={(e) => setWolIp(e.target.value)}
                placeholder={zh ? '子网 IP (可选)' : 'IP (opt)'}
                className="rounded-xl border border-white/[0.1] bg-[#0A0C12] px-2.5 py-2 text-xs font-mono-num text-white placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
              />
              <input
                type="number"
                min={1}
                max={30}
                value={wolPrefix}
                onChange={(e) => setWolPrefix(Number(e.target.value) || 24)}
                className="rounded-xl border border-white/[0.1] bg-[#0A0C12] px-2 py-2 text-center text-xs font-mono-num text-white focus:border-indigo-400/55 focus:outline-none"
              />
            </div>
          </div>

          <div className="flex items-center justify-between pt-2">
            <button
              type="button"
              disabled={!wolMac.trim()}
              onClick={() => {
                postCommand({
                  type: 'updateRecent',
                  key: recent.key,
                  remark,
                  wolMac,
                  wolIp,
                  wolPrefix,
                });
                postCommand({ type: 'wakeRecent', key: recent.key });
              }}
              className="inline-flex items-center gap-1.5 rounded-xl border border-sky-400/25 bg-sky-500/12 px-3 py-1.5 text-xs font-medium text-sky-300 hover:bg-sky-500/20 disabled:opacity-40 cursor-pointer"
            >
              <Radar className="h-3.5 w-3.5" />
              <span>{zh ? '发送 WoL 唤醒' : 'Send WoL'}</span>
            </button>

            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onClose}
                className="rounded-xl px-3 py-1.5 text-xs text-zinc-400 hover:text-white cursor-pointer"
              >
                {zh ? '取消' : 'Cancel'}
              </button>
              <button
                type="button"
                onClick={() => {
                  postCommand({
                    type: 'updateRecent',
                    key: recent.key,
                    remark,
                    wolMac,
                    wolIp,
                    wolPrefix,
                  });
                  onClose();
                }}
                className="primary-cta rounded-xl px-4 py-1.5 text-xs font-medium text-white cursor-pointer"
              >
                {zh ? '保存' : 'Save'}
              </button>
            </div>
          </div>
        </div>
      )}
    </Modal>
  );
}

export function AddTrustedModal({
  open,
  onClose,
  zh,
}: {
  open: boolean;
  onClose: () => void;
  zh: boolean;
}) {
  const [deviceId, setDeviceId] = useState('');
  const [publicKey, setPublicKey] = useState('');
  const [name, setName] = useState('');

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={zh ? '添加受信任主控设备' : 'Add Trusted Controller'}
      subtitle={zh ? '信任后该设备可免密直连本机' : 'Trusted controllers can connect without a code'}
    >
      <div className="space-y-3.5">
        <input
          type="text"
          value={deviceId}
          onChange={(e) => setDeviceId(e.target.value)}
          placeholder={zh ? '对方 16 位设备 ID' : '16-char Device ID'}
          className="w-full rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs font-mono-num text-white placeholder:font-sans placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
        />
        <input
          type="text"
          value={publicKey}
          onChange={(e) => setPublicKey(e.target.value)}
          placeholder={zh ? '对方 Base64 Ed25519 公钥' : 'Base64 Ed25519 public key'}
          className="w-full rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs font-mono-num text-white placeholder:font-sans placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
        />
        <input
          type="text"
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={zh ? '备注名称（可选）' : 'Name (optional)'}
          className="w-full rounded-xl border border-white/[0.1] bg-[#0A0C12] px-3 py-2 text-xs text-white placeholder:text-zinc-500 focus:border-indigo-400/55 focus:outline-none"
        />
        <div className="flex justify-end gap-2 pt-2">
          <button
            type="button"
            onClick={onClose}
            className="rounded-xl px-3.5 py-1.5 text-xs text-zinc-400 hover:text-white cursor-pointer"
          >
            {zh ? '取消' : 'Cancel'}
          </button>
          <button
            type="button"
            disabled={!deviceId.trim() || !publicKey.trim()}
            onClick={() => {
              postCommand({ type: 'addTrusted', deviceId, publicKey, name });
              setDeviceId('');
              setPublicKey('');
              setName('');
              onClose();
            }}
            className="primary-cta rounded-xl px-4 py-1.5 text-xs font-medium text-white cursor-pointer disabled:opacity-40"
          >
            {zh ? '确认添加' : 'Add'}
          </button>
        </div>
      </div>
    </Modal>
  );
}

export function PowerConfirmModal({
  pending,
  onClose,
  zh,
}: {
  pending: { dev: WebServerDevice; action: 'wake' | 'reboot' | 'shutdown' } | null;
  onClose: () => void;
  zh: boolean;
}) {
  const actionLabel =
    pending?.action === 'wake'
      ? zh
        ? '发送远程唤醒'
        : 'Wake'
      : pending?.action === 'reboot'
        ? zh
          ? '重启远程设备'
          : 'Reboot'
        : zh
          ? '关闭远程设备电源'
          : 'Shutdown';

  return (
    <Modal open={!!pending} onClose={onClose} title={actionLabel} subtitle={pending?.dev.alias}>
      {pending && (
        <div className="space-y-4">
          <div className="flex items-center gap-3 text-xs text-zinc-300">
            <Power className="h-5 w-5 text-amber-400 shrink-0" />
            <span>
              {zh
                ? `确定对设备「${pending.dev.alias || pending.dev.formattedId}」执行「${actionLabel}」吗？`
                : `Confirm ${actionLabel} on ${pending.dev.alias || pending.dev.formattedId}?`}
            </span>
          </div>
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-xl px-3.5 py-1.5 text-xs text-zinc-400 hover:text-white cursor-pointer"
            >
              {zh ? '取消' : 'Cancel'}
            </button>
            <button
              type="button"
              onClick={() => {
                postCommand({
                  type: 'powerServerDevice',
                  deviceId: pending.dev.deviceId,
                  action: pending.action,
                });
                onClose();
              }}
              className="rounded-xl bg-rose-500 px-4 py-1.5 text-xs font-medium text-white hover:bg-rose-400 cursor-pointer"
            >
              {zh ? '确认执行' : 'Confirm'}
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

export function IncomingHostRequestModal({ state }: { state: WebState }) {
  const req = state.host.pendingRequest;
  const zh = state.effectiveLang === 'zh';
  if (!req) return null;

  const title = req.pairing
    ? zh
      ? '配对并信任设备'
      : 'Pair & Trust Device'
    : req.control
      ? zh
        ? '请求键鼠控制'
        : 'Control Request'
      : zh
        ? '请求连接本机'
        : 'Connection Request';

  return (
    <Modal
      open
      onClose={() =>
        !req.responding &&
        postCommand({ type: 'answerHostRequest', id: req.id, token: req.token, allow: false })
      }
      title={title}
    >
      <div className="space-y-4">
        <div className="rounded-xl border border-white/[0.08] bg-[#0A0C12] p-4 space-y-1">
          <div className="flex items-center gap-2 text-sm font-semibold text-white">
            <ShieldCheck className="h-4 w-4 text-indigo-400" />
            <span>{req.name}</span>
          </div>
          <div className="text-xs font-mono-num text-zinc-400">{req.formattedId}</div>
          {req.pairing && (
            <div className="pt-2">
              <div className="text-[11px] text-zinc-500">
                {zh ? '请核对配对码' : 'Verify pairing code'}
              </div>
              <div className="mt-1 text-xl font-semibold tracking-widest font-mono-num text-indigo-300">
                {req.pairing}
              </div>
            </div>
          )}
        </div>
        <div className="flex justify-end gap-2">
          <button
            type="button"
            disabled={req.responding}
            onClick={() =>
              postCommand({ type: 'answerHostRequest', id: req.id, token: req.token, allow: false })
            }
            className="rounded-xl border border-white/[0.1] bg-white/[0.05] px-4 py-2 text-xs text-zinc-200 hover:bg-white/[0.1] cursor-pointer"
          >
            {zh ? '拒绝' : 'Deny'}
          </button>
          <button
            type="button"
            disabled={req.responding}
            onClick={() =>
              postCommand({ type: 'answerHostRequest', id: req.id, token: req.token, allow: true })
            }
            className="primary-cta rounded-xl px-4 py-2 text-xs font-medium text-white cursor-pointer"
          >
            {zh ? '允许' : 'Allow'}
          </button>
        </div>
      </div>
    </Modal>
  );
}
