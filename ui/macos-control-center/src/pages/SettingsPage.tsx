import React, { useState } from 'react';
import {
  Activity,
  Cpu,
  Download,
  FolderOpen,
  Globe,
  Info,
  LogOut,
  MonitorCog,
  Server,
  Trash2,
} from 'lucide-react';
import { WebState, postCommand } from '../types';
import { BrandLogo, SegmentedControl, Switch } from '../components/Primitives';

type SettingsSection = 'server' | 'streaming' | 'diagnostics' | 'about';

export function SettingsPage({
  state,
  onOpenServerModal,
}: {
  state: WebState;
  onOpenServerModal: () => void;
}) {
  const zh = state.effectiveLang === 'zh';
  const [section, setSection] = useState<SettingsSection>('server');

  const navItems: Array<{ id: SettingsSection; label: string; icon: React.ReactNode }> = [
    { id: 'server', label: zh ? '服务器与账号' : 'Server & Account', icon: <Server className="h-4 w-4" /> },
    { id: 'streaming', label: zh ? '操控与画质' : 'Control & Video', icon: <MonitorCog className="h-4 w-4" /> },
    { id: 'diagnostics', label: zh ? '诊断与日志' : 'Diagnostics', icon: <Activity className="h-4 w-4" /> },
    { id: 'about', label: zh ? '关于 Farwing' : 'About', icon: <Info className="h-4 w-4" /> },
  ];

  return (
    <div className="space-y-6 pb-8 animate-fade-up">
      <div>
        <h1 className="text-[22px] font-semibold tracking-[-0.025em] text-white">
          {zh ? '偏好设置' : 'Settings'}
        </h1>
        <p className="mt-1 text-[13px] text-zinc-400">
          {zh
            ? '配置自建中继服务器、键鼠映射、硬件编解码默认值与诊断工具'
            : 'Configure your self-hosted relay server, input mapping, codec defaults, and diagnostics'}
        </p>
      </div>

      <div className="grid grid-cols-1 md:grid-cols-[190px_1fr] gap-5 items-start">
        {/* Sub-nav */}
        <div className="obsidian-card rounded-2xl p-1.5 space-y-0.5">
          {navItems.map((item) => {
            const active = item.id === section;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setSection(item.id)}
                className={`w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-[13px] font-medium transition cursor-pointer ${
                  active
                    ? 'bg-indigo-500/18 text-white border border-indigo-400/25'
                    : 'text-zinc-400 hover:bg-white/[0.05] hover:text-zinc-200 border border-transparent'
                }`}
              >
                <span className={active ? 'text-indigo-300' : 'text-zinc-500'}>{item.icon}</span>
                <span>{item.label}</span>
              </button>
            );
          })}
        </div>

        {/* Content */}
        <div className="space-y-4">
          {section === 'server' && (
            <>
              <div className="obsidian-card rounded-2xl p-5 space-y-4">
                <div className="flex items-start justify-between gap-4">
                  <div>
                    <h3 className="text-sm font-semibold text-white">
                      {zh ? '自建服务器与账号会话' : 'Server & Account Session'}
                    </h3>
                    <p className="mt-0.5 text-xs text-zinc-400">
                      {state.server.configured
                        ? state.server.origin
                        : zh
                          ? '当前未配置服务器，可随时使用纯直连模式'
                          : 'No server configured (direct mode active)'}
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={onOpenServerModal}
                    className="primary-cta rounded-xl px-3.5 py-1.5 text-xs font-medium text-white cursor-pointer"
                  >
                    {state.account
                      ? zh
                        ? '修改服务器 / 切换账号'
                        : 'Edit Server'
                      : zh
                        ? '配置服务器 / 登录'
                        : 'Configure & Sign In'}
                  </button>
                </div>

                {state.server.fingerprint && (
                  <div className="rounded-xl border border-white/[0.06] bg-[#0A0C12] px-3.5 py-2.5">
                    <div className="text-[10.5px] uppercase tracking-wider text-zinc-500">
                      TLS SHA-256 Pin
                    </div>
                    <div className="mt-1 font-mono-num text-[11.5px] text-zinc-300 break-all selectable">
                      {state.server.fingerprint}
                    </div>
                  </div>
                )}

                <div className="flex items-center justify-between pt-3 border-t border-white/[0.06]">
                  <div className="text-xs text-zinc-400">
                    {state.account ? (
                      <span>
                        {zh ? '当前已登录：' : 'Signed in as '}
                        <strong className="text-white">{state.account.username}</strong>
                      </span>
                    ) : (
                      <span>{zh ? '未登录账号' : 'Not signed in'}</span>
                    )}
                  </div>
                  <div className="flex items-center gap-2">
                    {state.account && (
                      <button
                        type="button"
                        onClick={() => postCommand({ type: 'logout' })}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.08] bg-white/[0.04] px-3 py-1.5 text-xs text-zinc-300 hover:bg-white/[0.09] transition cursor-pointer"
                      >
                        <LogOut className="h-3.5 w-3.5" />
                        <span>{zh ? '退出登录' : 'Sign out'}</span>
                      </button>
                    )}
                    {state.server.configured && (
                      <button
                        type="button"
                        onClick={() => postCommand({ type: 'clearServer' })}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-rose-500/20 bg-rose-500/10 px-3 py-1.5 text-xs text-rose-300 hover:bg-rose-500/20 transition cursor-pointer"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        <span>{zh ? '清除服务器' : 'Remove server'}</span>
                      </button>
                    )}
                  </div>
                </div>
              </div>

              <div className="obsidian-card rounded-2xl p-5 flex items-center justify-between gap-4">
                <div className="flex items-center gap-3">
                  <Globe className="h-4.5 w-4.5 text-indigo-400" />
                  <div>
                    <div className="text-sm font-medium text-white">{zh ? '界面语言' : 'Language'}</div>
                    <div className="text-xs text-zinc-400">
                      {zh ? '立即生效，同步控制中心与观看器' : 'Applies immediately across UI'}
                    </div>
                  </div>
                </div>
                <SegmentedControl
                  size="sm"
                  value={state.lang}
                  onChange={(choice) => postCommand({ type: 'setLanguage', choice })}
                  options={[
                    { value: 'auto', label: zh ? '跟随系统' : 'System' },
                    { value: 'zh', label: '简体中文' },
                    { value: 'en', label: 'English' },
                  ]}
                />
              </div>
            </>
          )}

          {section === 'streaming' && (
            <div className="obsidian-card rounded-2xl divide-y divide-white/[0.06]">
              <div className="p-4.5 flex items-center justify-between gap-4">
                <div>
                  <div className="text-sm font-medium text-white">
                    {zh ? '默认视频编码' : 'Preferred Video Codec'}
                  </div>
                  <div className="text-xs text-zinc-400">
                    {zh ? 'VideoToolbox 硬件零拷贝解码' : 'Hardware zero-copy VideoToolbox decoding'}
                  </div>
                </div>
                <SegmentedControl
                  size="sm"
                  value={state.prefs.defaultCodec}
                  onChange={(defaultCodec) => postCommand({ type: 'updatePrefs', defaultCodec })}
                  options={[
                    { value: 'auto', label: zh ? '自动' : 'Auto' },
                    { value: 'h264', label: 'H.264' },
                    { value: 'h265', label: 'HEVC' },
                  ]}
                />
              </div>

              <div className="p-4.5 flex items-center justify-between gap-4">
                <div>
                  <div className="text-sm font-medium text-white">
                    {zh ? '默认画质档位' : 'Default Quality'}
                  </div>
                  <div className="text-xs text-zinc-400">
                    {zh ? '可在远程连接中随时热切换' : 'Can also be switched live during any session'}
                  </div>
                </div>
                <SegmentedControl
                  size="sm"
                  value={state.prefs.defaultQuality}
                  onChange={(defaultQuality) => postCommand({ type: 'updatePrefs', defaultQuality })}
                  options={[
                    { value: 'auto', label: zh ? '自动' : 'Auto' },
                    { value: 'ultra', label: zh ? '超清' : 'Ultra' },
                    { value: 'high', label: zh ? '高清' : 'High' },
                    { value: 'low', label: zh ? '流畅' : 'Low' },
                  ]}
                />
              </div>

              {[
                {
                  title: zh ? '映射 macOS Command ↔ Windows Ctrl' : 'Map Command ↔ Ctrl',
                  desc: zh
                    ? '远程控制 Windows 时用 ⌘C / ⌘V 自然复制粘贴'
                    : 'Use natural Cmd shortcuts when controlling Windows',
                  checked: state.prefs.swapCmdCtrl,
                  onChange: (swapCmdCtrl: boolean) =>
                    postCommand({ type: 'updatePrefs', swapCmdCtrl }),
                },
                {
                  title: zh ? '反转鼠标滚轮方向' : 'Invert Scroll Direction',
                  desc: zh ? '适配自然滚动与传统 Windows 滚轮习惯' : 'Match Windows wheel direction',
                  checked: state.prefs.invertScroll,
                  onChange: (invertScroll: boolean) =>
                    postCommand({ type: 'updatePrefs', invertScroll }),
                },
                {
                  title: zh ? '默认启用相对鼠标模式' : 'Default Relative Mouse',
                  desc: zh ? '适合 3D 建模或游戏视角操控' : 'Ideal for 3D viewports and games',
                  checked: state.prefs.relativeMouse,
                  onChange: (relativeMouse: boolean) =>
                    postCommand({ type: 'updatePrefs', relativeMouse }),
                },
                {
                  title: zh ? '关闭主窗口时最小化到菜单栏' : 'Minimize to Menu Bar on Close',
                  desc: zh ? '保持后台被控与快速托盘重连常驻' : 'Keep tray & host running in background',
                  checked: state.prefs.minimizeToTray,
                  onChange: (minimizeToTray: boolean) =>
                    postCommand({ type: 'updatePrefs', minimizeToTray }),
                },
              ].map((row) => (
                <div key={row.title} className="p-4.5 flex items-center justify-between gap-4">
                  <div>
                    <div className="text-sm font-medium text-white">{row.title}</div>
                    <div className="text-xs text-zinc-400">{row.desc}</div>
                  </div>
                  <Switch size="sm" checked={row.checked} onChange={row.onChange} />
                </div>
              ))}
            </div>
          )}

          {section === 'diagnostics' && (
            <div className="space-y-4">
              <div className="obsidian-card rounded-2xl p-5 space-y-3.5">
                <div className="flex items-center justify-between gap-3">
                  <div className="flex items-center gap-2.5">
                    <Cpu className="h-4.5 w-4.5 text-indigo-400" />
                    <div>
                      <div className="text-sm font-semibold text-white">
                        {zh ? 'VideoToolbox 硬件编解码自检' : 'VideoToolbox Hardware Probe'}
                      </div>
                      <div className="text-xs text-zinc-400">H.264 / HEVC · Display · TCC</div>
                    </div>
                  </div>
                  <button
                    type="button"
                    disabled={state.diag.running}
                    onClick={() => postCommand({ type: 'runHardwareDiag' })}
                    className="primary-cta rounded-xl px-3.5 py-1.5 text-xs font-medium text-white cursor-pointer disabled:opacity-50"
                  >
                    {state.diag.running
                      ? zh
                        ? '检测中…'
                        : 'Running…'
                      : zh
                        ? '运行自检'
                        : 'Run Probe'}
                  </button>
                </div>

                {state.diag.output && (
                  <pre className="rounded-xl border border-white/[0.07] bg-[#08090E] p-3.5 text-[11.5px] leading-relaxed font-mono-num text-zinc-300 overflow-x-auto whitespace-pre-wrap selectable">
                    {state.diag.output}
                  </pre>
                )}
              </div>

              <div className="obsidian-card rounded-2xl p-5 space-y-3.5">
                <div className="flex items-center justify-between gap-3 flex-wrap">
                  <div>
                    <div className="text-sm font-semibold text-white">
                      {zh ? '日志与诊断包' : 'Logs & Diagnostic Bundle'}
                    </div>
                    <div className="text-xs text-zinc-400">
                      {zh
                        ? '自动脱敏本机 IP、账号与设备 ID 后打包 ZIP'
                        : 'Automatically redacts local IPs, usernames, and device IDs'}
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => postCommand({ type: 'openLogFolder' })}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.08] bg-white/[0.04] px-3 py-1.5 text-xs text-zinc-200 hover:bg-white/[0.09] transition cursor-pointer"
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                      <span>{zh ? '打开日志目录' : 'Open Logs'}</span>
                    </button>
                    <button
                      type="button"
                      disabled={state.diag.exporting}
                      onClick={() => postCommand({ type: 'exportDiagnostics' })}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-indigo-400/30 bg-indigo-500/15 px-3 py-1.5 text-xs font-medium text-indigo-200 hover:bg-indigo-500/25 transition cursor-pointer disabled:opacity-50"
                    >
                      <Download className="h-3.5 w-3.5" />
                      <span>{zh ? '导出诊断包' : 'Export ZIP'}</span>
                    </button>
                  </div>
                </div>

                {state.diag.exporting && (
                  <div className="space-y-1.5">
                    <div className="flex justify-between text-xs text-zinc-400">
                      <span>{state.diag.exportStage}</span>
                      <span className="font-mono-num">
                        {Math.round(state.diag.exportProgress * 100)}%
                      </span>
                    </div>
                    <div className="h-1.5 w-full rounded-full bg-white/[0.08] overflow-hidden">
                      <div
                        className="h-full bg-indigo-400 transition-all"
                        style={{ width: `${Math.round(state.diag.exportProgress * 100)}%` }}
                      />
                    </div>
                  </div>
                )}

                {state.diag.exportPath && (
                  <div className="flex items-center justify-between gap-3 rounded-xl border border-emerald-400/25 bg-emerald-500/10 px-3.5 py-2 text-xs text-emerald-200">
                    <span className="font-mono-num truncate">{state.diag.exportPath}</span>
                    <button
                      type="button"
                      onClick={() =>
                        postCommand({ type: 'revealPath', path: state.diag.exportPath })
                      }
                      className="shrink-0 rounded-lg bg-emerald-400/20 px-2.5 py-1 font-medium hover:bg-emerald-400/30 cursor-pointer"
                    >
                      {zh ? '在 Finder 中显示' : 'Show in Finder'}
                    </button>
                  </div>
                )}

                {state.diag.exportError && (
                  <div className="rounded-xl border border-rose-400/25 bg-rose-500/10 px-3.5 py-2 text-xs text-rose-200">
                    {state.diag.exportError}
                  </div>
                )}
              </div>
            </div>
          )}

          {section === 'about' && (
            <div className="obsidian-card rounded-2xl p-6 space-y-5">
              <div className="flex items-center justify-between gap-4">
                <div className="flex items-center gap-3.5">
                  <BrandLogo size={42} />
                  <div>
                    <div className="text-lg font-semibold text-white">Farwing</div>
                    <div className="text-xs font-mono-num text-zinc-400">
                      v{state.version} · macOS {state.arch} · Metal + VideoToolbox + WKWebView
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  disabled={!state.server.configured}
                  onClick={() => postCommand({ type: 'checkUpdates' })}
                  className="primary-cta rounded-xl px-4 py-2 text-xs font-medium text-white cursor-pointer disabled:opacity-40"
                >
                  {zh ? '检查更新' : 'Check Updates'}
                </button>
              </div>
              <p className="text-xs leading-relaxed text-zinc-400">
                {zh
                  ? '自托管、零拷贝硬件解码远程桌面与低延迟串流客户端。按 GNU Affero 通用公共许可证第 3 版（AGPL-3.0-only）发布。'
                  : 'Self-hosted, zero-copy hardware-accelerated remote desktop & low-latency streaming client. Licensed under AGPL-3.0-only.'}
              </p>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
