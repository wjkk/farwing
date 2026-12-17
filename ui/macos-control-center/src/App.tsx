import React, { useEffect, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  Command as CommandIcon,
  Monitor,
  Server,
  Settings,
  Shield,
  X,
} from 'lucide-react';
import { WebRecent, WebServerDevice, WebState, postCommand } from './types';
import { BrandLogo, DragRegion, StatusDot } from './components/Primitives';
import { DevicesPage } from './pages/DevicesPage';
import { HostPage } from './pages/HostPage';
import { RecordsPage } from './pages/RecordsPage';
import { SettingsPage } from './pages/SettingsPage';
import { CommandPalette } from './components/CommandPalette';
import {
  AddTrustedModal,
  IncomingHostRequestModal,
  PowerConfirmModal,
  QuickConnectModal,
  RecentDetailModal,
  ServerModal,
  UnlockModal,
} from './components/Modals';

type Page = 'devices' | 'host' | 'records' | 'settings';

const FALLBACK_STATE: WebState = {
  version: '0.2.1',
  arch: 'aarch64',
  lang: 'auto',
  effectiveLang: 'zh',
  toast: null,
  server: {
    configured: false,
    origin: '',
    fingerprint: '',
    busy: false,
    probeOutput: null,
    probeSha256: null,
    devicesLoading: false,
    devicesError: null,
    powerBusy: false,
  },
  account: null,
  serverDevices: [],
  sharedDevices: [],
  lan: { scanning: false, error: null, hosts: [] },
  recents: [],
  localDevice: null,
  host: {
    running: false,
    starting: false,
    connected: false,
    modeLabel: '',
    listeningPort: null,
    codecsLabel: '',
    presenceLabel: '',
    lastError: null,
    serverless: true,
    hostPort: '28890',
    access: null,
    pendingRequest: null,
  },
  trusted: [],
  tcc: { screenRecording: false, accessibility: false },
  service: {
    installed: false,
    loaded: false,
    running: false,
    pid: null,
    label: '',
    plistPath: '',
    state: '未安装',
    serverless: true,
    port: '28890',
  },
  records: {
    loading: false,
    error: null,
    local: [],
    serverConnections: [],
    serverEvents: [],
    moreConnections: false,
    moreEvents: false,
  },
  prefs: {
    directAddress: '',
    authMode: 'code',
    minimizeToTray: true,
    swapCmdCtrl: true,
    invertScroll: false,
    relativeMouse: false,
    defaultCodec: 'auto',
    defaultQuality: 'auto',
  },
  diag: {
    running: false,
    output: null,
    exporting: false,
    exportProgress: 0,
    exportStage: '',
    exportPath: null,
    exportError: null,
  },
};

export function App() {
  const [state, setState] = useState<WebState>(FALLBACK_STATE);
  const [page, setPage] = useState<Page>('devices');
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [quickConnectOpen, setQuickConnectOpen] = useState(false);
  const [serverModalOpen, setServerModalOpen] = useState(false);
  const [addTrustedOpen, setAddTrustedOpen] = useState(false);
  const [unlockTarget, setUnlockTarget] = useState<{
    key: string;
    label: string;
    hasUnlock: boolean;
    autoUnlock: boolean;
  } | null>(null);
  const [recentDetail, setRecentDetail] = useState<WebRecent | null>(null);
  const [powerConfirm, setPowerConfirm] = useState<{
    dev: WebServerDevice;
    action: 'wake' | 'reboot' | 'shutdown';
  } | null>(null);

  useEffect(() => {
    window.__farwingState = (next: WebState) => {
      setState(next);
    };
    postCommand({ type: 'refresh' });
    return () => {
      delete window.__farwingState;
    };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setPaletteOpen((v) => !v);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const zh = state.effectiveLang === 'zh';
  const localId = state.localDevice?.deviceId || '';
  const onlineCount = state.serverDevices.filter(
    (d) => d.online && (!localId || d.deviceId !== localId),
  ).length;

  const navItems: Array<{
    id: Page;
    label: string;
    icon: React.ReactNode;
    badge?: React.ReactNode;
  }> = [
    {
      id: 'devices',
      label: state.account
        ? zh
          ? '我的设备'
          : 'My Devices'
        : zh
          ? '远程连接'
          : 'Connect',
      icon: <Monitor className="h-4 w-4" />,
      badge:
        onlineCount > 0 ? (
          <span className="font-mono-num text-[10.5px] rounded-full bg-emerald-500/18 px-1.5 py-0.2 text-emerald-300">
            {onlineCount}
          </span>
        ) : undefined,
    },
    {
      id: 'host',
      label: zh ? '本机被控' : 'This Device',
      icon: <Shield className="h-4 w-4" />,
      badge:
        state.host.running || state.host.starting ? (
          <StatusDot
            tone={state.host.connected ? 'emerald' : 'indigo'}
            pulse={state.host.running || state.host.starting}
          />
        ) : undefined,
    },
    {
      id: 'records',
      label: zh ? '连接记录' : 'Records',
      icon: <Clock className="h-4 w-4" />,
    },
    {
      id: 'settings',
      label: zh ? '偏好设置' : 'Settings',
      icon: <Settings className="h-4 w-4" />,
    },
  ];

  const serverShort = state.server.origin
    .replace(/^https?:\/\//, '')
    .replace(/\/$/, '');

  return (
    <div className="h-screen w-screen flex obsidian-canvas text-[#ECEEF4] overflow-hidden">
      {/* Left Navigation Sidebar */}
      <aside className="w-[228px] shrink-0 flex flex-col border-r border-white/[0.065] bg-[#0B0D14]/92 backdrop-blur-xl">
        {/* Top macOS traffic-light integrated drag header */}
        <DragRegion className="h-12 flex items-center justify-end px-4 shrink-0">
          <div className="flex items-center gap-2">
            <BrandLogo size={20} />
            <span className="text-[13.5px] font-semibold tracking-[-0.02em] text-white">
              Farwing
            </span>
            <span className="rounded-md bg-white/[0.06] px-1.5 py-0.5 font-mono-num text-[10px] text-zinc-400">
              {state.version}
            </span>
          </div>
        </DragRegion>

        {/* Global ⌘K trigger */}
        <div className="px-3 pt-1 pb-3">
          <button
            type="button"
            onClick={() => setPaletteOpen(true)}
            className="w-full flex items-center justify-between gap-2 rounded-xl border border-white/[0.08] bg-white/[0.03] px-3 py-2 text-xs text-zinc-400 hover:bg-white/[0.06] hover:border-white/[0.14] hover:text-zinc-200 transition cursor-pointer"
          >
            <span className="truncate">{zh ? '快速连接或命令…' : 'Quick connect…'}</span>
            <kbd className="inline-flex items-center gap-0.5 rounded-md border border-white/[0.09] bg-white/[0.05] px-1.5 py-0.5 font-mono-num text-[10px] text-zinc-400">
              <CommandIcon className="h-2.5 w-2.5" />K
            </kbd>
          </button>
        </div>

        {/* Nav Items */}
        <nav className="flex-1 px-2.5 space-y-0.5 overflow-y-auto">
          {navItems.map((item) => {
            const active = page === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setPage(item.id)}
                className={`relative w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-[13px] font-medium transition cursor-pointer ${
                  active
                    ? 'bg-white/[0.08] text-white shadow-[inset_0_1px_0_rgba(255,255,255,0.08)]'
                    : 'text-zinc-400 hover:bg-white/[0.04] hover:text-zinc-200'
                }`}
              >
                {active && (
                  <span className="absolute left-0 top-2 bottom-2 w-[3px] rounded-r-full bg-indigo-400 shadow-[0_0_10px_rgba(129,140,248,0.8)]" />
                )}
                <div className="flex items-center gap-2.5">
                  <span className={active ? 'text-indigo-300' : 'text-zinc-500'}>{item.icon}</span>
                  <span>{item.label}</span>
                </div>
                {item.badge}
              </button>
            );
          })}
        </nav>

        {/* Bottom Status & Account Dock */}
        <div className="p-3 border-t border-white/[0.06] space-y-2">
          {/* Compact Host Status Pill */}
          <button
            type="button"
            onClick={() => setPage('host')}
            className="w-full flex items-center justify-between gap-2 rounded-xl border border-white/[0.06] bg-white/[0.025] px-3 py-2 text-[11.5px] hover:bg-white/[0.055] transition cursor-pointer"
          >
            <div className="flex items-center gap-2 min-w-0">
              <StatusDot
                tone={
                  state.host.connected
                    ? 'emerald'
                    : state.host.running
                      ? 'indigo'
                      : 'zinc'
                }
                pulse={state.host.running || state.host.starting}
              />
              <span className="truncate text-zinc-300">
                {state.host.connected
                  ? zh
                    ? '正在被远控'
                    : 'Controlled'
                  : state.host.running
                    ? zh
                      ? '本机被控在线'
                      : 'Host online'
                    : zh
                      ? '本机被控未开启'
                      : 'Host standby'}
              </span>
            </div>
            {state.host.listeningPort && (
              <span className="font-mono-num text-[10.5px] text-zinc-500">
                :{state.host.listeningPort}
              </span>
            )}
          </button>

          {/* Account / Server Footer */}
          <button
            type="button"
            onClick={() => setServerModalOpen(true)}
            className="w-full flex items-center gap-2.5 rounded-xl border border-white/[0.07] bg-white/[0.03] px-3 py-2.5 text-left hover:bg-white/[0.07] hover:border-white/[0.14] transition cursor-pointer"
          >
            <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-gradient-to-br from-indigo-500/80 to-violet-600/80 text-xs font-semibold text-white shadow-inner">
              {state.account ? (
                state.account.username.slice(0, 1).toUpperCase()
              ) : (
                <Server className="h-3.5 w-3.5" />
              )}
            </div>
            <div className="min-w-0 flex-1">
              <div className="truncate text-xs font-semibold text-white">
                {state.account
                  ? state.account.username
                  : state.server.configured
                    ? zh
                      ? '未登录账号'
                      : 'Signed out'
                    : zh
                      ? '绑定中继服务器'
                      : 'Connect Server'}
              </div>
              <div className="truncate text-[10.5px] font-mono-num text-zinc-400">
                {serverShort || (zh ? '纯直连模式' : 'Direct only')}
              </div>
            </div>
          </button>
        </div>
      </aside>

      {/* Main Content Stage */}
      <main className="flex-1 flex flex-col min-w-0 overflow-hidden">
        {/* Top Frameless Drag Strip */}
        <DragRegion className="h-10 shrink-0 flex items-center justify-end px-6 border-b border-white/[0.04]">
          {state.server.devicesError && (
            <div className="flex items-center gap-1.5 text-[11px] text-amber-300/90">
              <StatusDot tone="amber" />
              <span>{zh ? '服务器同步异常' : 'Sync issue'}</span>
            </div>
          )}
        </DragRegion>

        {/* Scrollable Workspace */}
        <div className="flex-1 overflow-y-auto px-7 pt-5">
          <div className="mx-auto max-w-5xl">
            {page === 'devices' && (
              <DevicesPage
                state={state}
                onOpenUnlock={(key, label, hasUnlock, autoUnlock) =>
                  setUnlockTarget({ key, label, hasUnlock, autoUnlock })
                }
                onOpenRecentDetail={(rec) => setRecentDetail(rec)}
                onOpenServerModal={() => setServerModalOpen(true)}
                onOpenQuickConnect={() => setQuickConnectOpen(true)}
                onGoHost={() => setPage('host')}
                onConfirmPower={(dev, action) => setPowerConfirm({ dev, action })}
              />
            )}
            {page === 'host' && (
              <HostPage state={state} onOpenAddTrusted={() => setAddTrustedOpen(true)} />
            )}
            {page === 'records' && (
              <RecordsPage state={state} onOpenServerModal={() => setServerModalOpen(true)} />
            )}
            {page === 'settings' && (
              <SettingsPage state={state} onOpenServerModal={() => setServerModalOpen(true)} />
            )}
          </div>
        </div>
      </main>

      {/* Global Toast Notification */}
      {state.toast && (
        <div className="fixed bottom-5 right-5 z-50 animate-fade-up max-w-sm">
          <div
            className={`flex items-center gap-2.5 rounded-2xl border px-4 py-3 text-xs shadow-2xl backdrop-blur-xl ${
              state.toast.isError
                ? 'border-amber-400/30 bg-[#1B1512]/95 text-amber-100'
                : 'border-emerald-400/30 bg-[#0F1A17]/95 text-emerald-100'
            }`}
          >
            {state.toast.isError ? (
              <AlertTriangle className="h-4 w-4 text-amber-400 shrink-0" />
            ) : (
              <CheckCircle2 className="h-4 w-4 text-emerald-400 shrink-0" />
            )}
            <span className="leading-snug">{state.toast.message}</span>
            <button
              type="button"
              onClick={() => postCommand({ type: 'dismissToast' })}
              className="ml-1 rounded-md p-0.5 text-white/50 hover:text-white cursor-pointer"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      )}

      {/* Command Palette & Modals */}
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        state={state}
        onNavigate={(next) => setPage(next)}
      />
      <QuickConnectModal
        open={quickConnectOpen}
        onClose={() => setQuickConnectOpen(false)}
        state={state}
      />
      <ServerModal
        open={serverModalOpen}
        onClose={() => setServerModalOpen(false)}
        state={state}
      />
      <UnlockModal target={unlockTarget} onClose={() => setUnlockTarget(null)} zh={zh} />
      <RecentDetailModal recent={recentDetail} onClose={() => setRecentDetail(null)} zh={zh} />
      <AddTrustedModal
        open={addTrustedOpen}
        onClose={() => setAddTrustedOpen(false)}
        zh={zh}
      />
      <PowerConfirmModal
        pending={powerConfirm}
        onClose={() => setPowerConfirm(null)}
        zh={zh}
      />
      <IncomingHostRequestModal state={state} />
    </div>
  );
}
