import React, { useState } from 'react';
import {
  CheckCircle2,
  Copy,
  Eye,
  EyeOff,
  KeyRound,
  Play,
  Plus,
  RefreshCw,
  ServerCog,
  Shield,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Square,
  Trash2,
  ExternalLink,
} from 'lucide-react';
import { WebState, postCommand } from '../types';
import { SegmentedControl, StatusDot, Switch } from '../components/Primitives';

const ALL_CAPS: Array<{ id: string; zh: string; en: string }> = [
  { id: 'view', zh: '观看画面', en: 'View' },
  { id: 'control', zh: '键鼠控制', en: 'Control' },
  { id: 'audio', zh: '系统声音', en: 'Audio' },
  { id: 'clipboard', zh: '剪贴板', en: 'Clipboard' },
  { id: 'files', zh: '文件传输', en: 'Files' },
  { id: 'ports', zh: '端口转发', en: 'Ports' },
  { id: 'display', zh: '分辨率调节', en: 'Display' },
  { id: 'power', zh: '电源管理', en: 'Power' },
  { id: 'annotation', zh: '屏幕批注', en: 'Annotate' },
];

export function HostPage({
  state,
  onOpenAddTrusted,
}: {
  state: WebState;
  onOpenAddTrusted: () => void;
}) {
  const zh = state.effectiveLang === 'zh';
  const { host, localDevice, tcc, service, trusted } = state;
  const [showCode, setShowCode] = useState(false);
  const [showAccessConfig, setShowAccessConfig] = useState(false);
  const [customCode, setCustomCode] = useState('');
  const [hostPort, setHostPort] = useState(host.hostPort);
  const [servicePort, setServicePort] = useState(service.port);
  const [expandedTrusted, setExpandedTrusted] = useState<string | null>(null);

  const access = host.access;
  const hostActive = host.running || host.starting;

  const toggleCap = (current: string[], cap: string) =>
    current.includes(cap) ? current.filter((c) => c !== cap) : [...current, cap];

  return (
    <div className="space-y-6 pb-8 animate-fade-up">
      {/* Header */}
      <div className="flex items-end justify-between gap-4">
        <div>
          <h1 className="text-[22px] font-semibold tracking-[-0.025em] text-white">
            {zh ? '本机被控中心' : 'This Device'}
          </h1>
          <p className="mt-1 text-[13px] text-zinc-400">
            {zh
              ? '管理本机远程接入开关、临时访问码、macOS 系统权限与后台常驻服务'
              : 'Manage incoming access, temporary access codes, macOS permissions, and LaunchAgent'}
          </p>
        </div>
        <button
          type="button"
          onClick={() => postCommand({ type: 'refresh' })}
          className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.08] bg-white/[0.04] px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-white/[0.08] transition cursor-pointer"
        >
          <RefreshCw className="h-3.5 w-3.5 text-zinc-400" />
          <span>{zh ? '刷新状态' : 'Refresh'}</span>
        </button>
      </div>

      {/* Hero Host Status Studio Banner */}
      <div className="obsidian-card rounded-2xl p-5 relative overflow-hidden">
        <div
          className={`pointer-events-none absolute -top-20 -right-12 h-56 w-80 rounded-full blur-3xl transition-opacity duration-500 ${
            host.connected
              ? 'bg-emerald-500/22 opacity-100'
              : host.running
                ? 'bg-indigo-500/18 opacity-100'
                : 'bg-zinc-600/10 opacity-40'
          }`}
        />

        <div className="flex items-center justify-between gap-4 flex-wrap relative">
          <div className="flex items-center gap-4">
            <div
              className={`flex h-12 w-12 items-center justify-center rounded-2xl border ${
                host.connected
                  ? 'border-emerald-400/35 bg-emerald-500/15 text-emerald-300 shadow-[0_0_24px_rgba(16,185,129,0.28)]'
                  : host.running
                    ? 'border-indigo-400/30 bg-indigo-500/15 text-indigo-300'
                    : 'border-white/[0.08] bg-white/[0.04] text-zinc-400'
              }`}
            >
              <Shield className="h-5.5 w-5.5" />
            </div>
            <div>
              <div className="flex items-center gap-2.5">
                <h2 className="text-[16px] font-semibold text-white">
                  {localDevice?.name || 'Mac'}
                </h2>
                <span className="inline-flex items-center gap-1.5 rounded-full border border-white/[0.08] bg-white/[0.04] px-2.5 py-0.5 text-[11px] font-medium">
                  <StatusDot
                    tone={host.connected ? 'emerald' : host.running ? 'indigo' : host.starting ? 'amber' : 'zinc'}
                    pulse={host.running || host.starting}
                  />
                  <span
                    className={
                      host.connected
                        ? 'text-emerald-300'
                        : host.running
                          ? 'text-indigo-300'
                          : 'text-zinc-400'
                    }
                  >
                    {host.connected
                      ? zh
                        ? '正在被远程控制'
                        : 'Being controlled'
                      : host.starting
                        ? zh
                          ? '正在启动…'
                          : 'Starting…'
                        : host.running
                          ? zh
                            ? '允许接入中'
                            : 'Listening'
                          : zh
                            ? '已关闭远程接入'
                            : 'Standby'}
                  </span>
                </span>
              </div>
              <p className="mt-1 text-xs text-zinc-400">
                {host.running
                  ? `${host.presenceLabel}${host.listeningPort ? ` · TCP/UDP ${host.listeningPort}` : ''}${host.codecsLabel ? ` · ${host.codecsLabel}` : ''}`
                  : zh
                    ? '开启后允许已信任设备或持访问码的主控端连接这台 Mac'
                    : 'Turn on to accept connections from trusted devices or guests with an access code'}
              </p>
            </div>
          </div>

          <div className="flex items-center gap-4">
            <div className="flex items-center gap-2 text-xs text-zinc-400">
              <span>{zh ? '允许连接本机' : 'Allow access'}</span>
              <Switch
                checked={hostActive}
                accent="emerald"
                onChange={(enable) => postCommand({ type: 'toggleHost', enable })}
              />
            </div>
          </div>
        </div>

        {/* Inline Host Network Mode & Port Strip */}
        <div className="mt-4 pt-3.5 border-t border-white/[0.06] flex items-center justify-between gap-4 flex-wrap text-xs">
          <div className="flex items-center gap-4 flex-wrap">
            {localDevice && (
              <>
                <button
                  type="button"
                  onClick={() =>
                    postCommand({
                      type: 'copyText',
                      text: localDevice.deviceId,
                      label: zh ? '设备 ID 已复制' : 'Device ID copied',
                    })
                  }
                  className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.07] bg-white/[0.03] px-2.5 py-1 text-zinc-300 hover:bg-white/[0.08] transition cursor-pointer"
                >
                  <span className="text-zinc-500">ID</span>
                  <span className="font-mono-num text-white">{localDevice.formattedId}</span>
                  <Copy className="h-3 w-3 text-zinc-500" />
                </button>
                {localDevice.localIps.slice(0, 2).map((ip) => (
                  <button
                    key={ip}
                    type="button"
                    onClick={() =>
                      postCommand({
                        type: 'copyText',
                        text: `${ip}:${host.listeningPort || host.hostPort}`,
                        label: zh ? '局域网直连地址已复制' : 'LAN address copied',
                      })
                    }
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.07] bg-white/[0.03] px-2.5 py-1 text-zinc-300 hover:bg-white/[0.08] transition cursor-pointer"
                  >
                    <span className="text-zinc-500">LAN</span>
                    <span className="font-mono-num">
                      {ip}:{host.listeningPort || host.hostPort}
                    </span>
                    <Copy className="h-3 w-3 text-zinc-500" />
                  </button>
                ))}
              </>
            )}
          </div>

          <div className="flex items-center gap-3">
            <label className="inline-flex items-center gap-1.5 text-zinc-400">
              <span>{zh ? '纯直连' : 'Direct only'}</span>
              <Switch
                size="sm"
                checked={host.serverless}
                disabled={hostActive}
                onChange={(serverless) =>
                  postCommand({ type: 'setHostConfig', serverless, port: hostPort })
                }
              />
            </label>
            <div className="inline-flex items-center gap-1.5">
              <span className="text-zinc-500">{zh ? '端口' : 'Port'}</span>
              <input
                type="text"
                value={hostPort}
                disabled={hostActive}
                onChange={(e) => setHostPort(e.target.value)}
                onBlur={() =>
                  postCommand({ type: 'setHostConfig', serverless: host.serverless, port: hostPort })
                }
                className="w-18 rounded-lg border border-white/[0.08] bg-[#0B0D14] px-2 py-1 text-center font-mono-num text-xs text-white focus:border-indigo-400/50 focus:outline-none disabled:opacity-50"
              />
            </div>
          </div>
        </div>

        {host.lastError && (
          <div className="mt-3 rounded-xl border border-amber-400/25 bg-amber-500/10 px-3.5 py-2 text-xs text-amber-200">
            {host.lastError}
          </div>
        )}
      </div>

      {/* 2-Column Bento: Access Code Studio + Permissions & Service */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        {/* Left: Access Code Studio */}
        <div className="obsidian-card rounded-2xl p-5 flex flex-col justify-between gap-4">
          <div className="flex items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-indigo-500/15 border border-indigo-400/25 text-indigo-300">
                <KeyRound className="h-4 w-4" />
              </div>
              <div>
                <h3 className="text-sm font-semibold text-white">
                  {zh ? '访客访问码' : 'Guest Access Code'}
                </h3>
                <p className="text-[11.5px] text-zinc-400">
                  {zh ? '临时协助或单次远程支持' : 'Temporary code for ad-hoc remote assistance'}
                </p>
              </div>
            </div>
            {access && (
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => setShowAccessConfig(!showAccessConfig)}
                  className={`rounded-lg p-1.5 transition cursor-pointer ${
                    showAccessConfig
                      ? 'bg-indigo-500/20 text-indigo-300'
                      : 'text-zinc-400 hover:bg-white/[0.07] hover:text-white'
                  }`}
                  title={zh ? '访问码策略与权限' : 'Access policy'}
                >
                  <SlidersHorizontal className="h-4 w-4" />
                </button>
                <Switch
                  size="sm"
                  checked={access.enabled}
                  disabled={access.saving}
                  onChange={(enabled) => postCommand({ type: 'updateAccess', enabled })}
                />
              </div>
            )}
          </div>

          {access && access.enabled ? (
            <div className="space-y-4">
              {/* Big Monospace Code Display */}
              <div className="rounded-xl border border-white/[0.08] bg-[#0A0C12] p-4 flex items-center justify-between gap-3">
                <div>
                  <div className="text-[10.5px] uppercase tracking-wider text-zinc-500">
                    {access.mode === 'confirmation'
                      ? zh
                        ? '无需密码 · 需本机确认'
                        : 'Approval required'
                      : zh
                        ? '当前有效访问码'
                        : 'Active Code'}
                  </div>
                  <div className="mt-1 text-2xl font-semibold tracking-[0.18em] font-mono-num text-white selectable">
                    {access.mode === 'confirmation'
                      ? 'CONFIRM'
                      : showCode
                        ? access.code || '—'
                        : '••••••••'}
                  </div>
                </div>
                <div className="flex items-center gap-1.5">
                  {access.mode !== 'confirmation' && (
                    <>
                      <button
                        type="button"
                        onClick={() => setShowCode(!showCode)}
                        className="rounded-lg border border-white/[0.08] bg-white/[0.04] p-2 text-zinc-300 hover:bg-white/[0.09] transition cursor-pointer"
                        title={showCode ? (zh ? '隐藏' : 'Hide') : zh ? '显示' : 'Show'}
                      >
                        {showCode ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                      </button>
                      <button
                        type="button"
                        onClick={() => postCommand({ type: 'updateAccess', refreshCode: true })}
                        className="rounded-lg border border-white/[0.08] bg-white/[0.04] p-2 text-zinc-300 hover:bg-white/[0.09] transition cursor-pointer"
                        title={zh ? '更换临时访问码' : 'Rotate code'}
                      >
                        <RefreshCw className="h-4 w-4" />
                      </button>
                    </>
                  )}
                </div>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() =>
                    postCommand({
                      type: 'copyText',
                      text: access.shareText,
                      label: zh ? '完整连接邀请已复制' : 'Invitation copied',
                    })
                  }
                  className="primary-cta flex-1 inline-flex items-center justify-center gap-1.5 rounded-xl py-2 text-xs font-medium text-white cursor-pointer"
                >
                  <Copy className="h-3.5 w-3.5" />
                  <span>{zh ? '复制邀请信息' : 'Copy Invitation'}</span>
                </button>
                {access.code && access.mode !== 'confirmation' && (
                  <button
                    type="button"
                    onClick={() =>
                      postCommand({
                        type: 'copyText',
                        text: access.code,
                        label: zh ? '访问码已复制' : 'Code copied',
                      })
                    }
                    className="rounded-xl border border-white/[0.09] bg-white/[0.04] px-3.5 py-2 text-xs font-medium text-zinc-200 hover:bg-white/[0.09] transition cursor-pointer"
                  >
                    {zh ? '仅复制码' : 'Copy Code'}
                  </button>
                )}
              </div>

              {/* Expandable Access Policy & Capability Matrix */}
              {showAccessConfig && (
                <div className="space-y-3 pt-3 border-t border-white/[0.06]">
                  <div className="space-y-1.5">
                    <div className="text-[11px] text-zinc-400">{zh ? '验证方式' : 'Verification'}</div>
                    <SegmentedControl
                      size="sm"
                      value={access.mode}
                      onChange={(mode) => postCommand({ type: 'updateAccess', mode })}
                      options={[
                        { value: 'password', label: zh ? '仅访问码' : 'Code' },
                        { value: 'confirmation', label: zh ? '本机确认' : 'Approval' },
                        { value: 'password_confirmation', label: zh ? '码+确认' : 'Both' },
                      ]}
                    />
                  </div>

                  {access.mode !== 'confirmation' && (
                    <div className="flex items-center gap-2">
                      <input
                        type="password"
                        value={customCode}
                        onChange={(e) => setCustomCode(e.target.value)}
                        placeholder={zh ? '设置自定义访问码 (8-16位字母数字)' : 'Custom code (8-16 chars)'}
                        className="flex-1 rounded-xl border border-white/[0.08] bg-[#0A0C12] px-3 py-1.5 text-xs text-white placeholder:text-zinc-500 focus:border-indigo-400/50 focus:outline-none"
                      />
                      <button
                        type="button"
                        disabled={customCode.length < 8}
                        onClick={() => {
                          postCommand({ type: 'updateAccess', customCode });
                          setCustomCode('');
                        }}
                        className="rounded-xl border border-white/[0.09] bg-white/[0.06] px-3 py-1.5 text-xs text-zinc-200 hover:bg-white/[0.11] disabled:opacity-40 transition cursor-pointer"
                      >
                        {zh ? '保存' : 'Save'}
                      </button>
                    </div>
                  )}

                  <div className="space-y-1.5">
                    <div className="text-[11px] text-zinc-400">{zh ? '访客权限范围' : 'Guest capabilities'}</div>
                    <div className="flex flex-wrap gap-1.5">
                      {access.offeredCaps.map((cap) => {
                        const on = access.grants.includes(cap.id);
                        return (
                          <button
                            key={cap.id}
                            type="button"
                            onClick={() =>
                              postCommand({
                                type: 'updateAccess',
                                grants: toggleCap(access.grants, cap.id),
                              })
                            }
                            className={`rounded-lg border px-2 py-1 text-[11px] font-medium transition cursor-pointer ${
                              on
                                ? 'border-indigo-400/35 bg-indigo-500/18 text-indigo-200'
                                : 'border-white/[0.07] bg-white/[0.03] text-zinc-500 hover:text-zinc-300'
                            }`}
                          >
                            {cap.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </div>
              )}

              {(access.error || access.saveError) && (
                <div className="rounded-xl border border-amber-400/25 bg-amber-500/10 px-3 py-2 text-xs text-amber-200 flex items-center justify-between gap-2">
                  <span>{access.error || access.saveError}</span>
                  {access.error && (
                    <button
                      type="button"
                      onClick={() => postCommand({ type: 'updateAccess', retry: true })}
                      className="rounded-lg bg-amber-400/20 px-2 py-0.5 font-medium cursor-pointer"
                    >
                      {zh ? '重试' : 'Retry'}
                    </button>
                  )}
                </div>
              )}
            </div>
          ) : (
            <div className="rounded-xl border border-dashed border-white/[0.08] p-5 text-center text-xs text-zinc-500">
              {zh
                ? '访问码已关闭。开启上方开关即可生成 8 位临时访问码供他人连接。'
                : 'Access code is disabled. Enable the switch above to generate one.'}
            </div>
          )}
        </div>

        {/* Right: macOS Permissions + LaunchAgent Service */}
        <div className="space-y-4">
          {/* macOS TCC Permissions */}
          <div className="obsidian-card rounded-2xl p-5 space-y-3.5">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2.5">
                <div
                  className={`flex h-8 w-8 items-center justify-center rounded-xl border ${
                    tcc.screenRecording && tcc.accessibility
                      ? 'bg-emerald-500/15 border-emerald-400/25 text-emerald-300'
                      : 'bg-amber-500/15 border-amber-400/25 text-amber-300'
                  }`}
                >
                  {tcc.screenRecording && tcc.accessibility ? (
                    <ShieldCheck className="h-4 w-4" />
                  ) : (
                    <ShieldAlert className="h-4 w-4" />
                  )}
                </div>
                <div>
                  <h3 className="text-sm font-semibold text-white">
                    {zh ? 'macOS 系统权限' : 'macOS Permissions'}
                  </h3>
                  <p className="text-[11.5px] text-zinc-400">
                    {zh ? '作为被控端采集画面与键鼠输入必需' : 'Required for screen capture & remote input'}
                  </p>
                </div>
              </div>
              <button
                type="button"
                onClick={() => postCommand({ type: 'refreshPermissions' })}
                className="rounded-lg p-1.5 text-zinc-400 hover:bg-white/[0.07] hover:text-white transition cursor-pointer"
              >
                <RefreshCw className="h-3.5 w-3.5" />
              </button>
            </div>

            <div className="space-y-2">
              {[
                {
                  screen: true,
                  title: zh ? '录屏与系统录音' : 'Screen & System Audio',
                  granted: tcc.screenRecording,
                },
                {
                  screen: false,
                  title: zh ? '辅助功能 (键鼠控制)' : 'Accessibility (Input)',
                  granted: tcc.accessibility,
                },
              ].map((perm) => (
                <div
                  key={String(perm.screen)}
                  className="flex items-center justify-between gap-2 rounded-xl border border-white/[0.06] bg-white/[0.02] px-3.5 py-2.5"
                >
                  <div className="flex items-center gap-2">
                    <CheckCircle2
                      className={`h-4 w-4 ${perm.granted ? 'text-emerald-400' : 'text-zinc-600'}`}
                    />
                    <span className="text-xs font-medium text-zinc-200">{perm.title}</span>
                  </div>
                  <div className="flex items-center gap-1.5">
                    {perm.granted ? (
                      <span className="rounded-full bg-emerald-500/15 px-2 py-0.5 text-[10.5px] font-medium text-emerald-300">
                        {zh ? '已授权' : 'Granted'}
                      </span>
                    ) : (
                      <button
                        type="button"
                        onClick={() =>
                          postCommand({ type: 'requestPermission', screen: perm.screen })
                        }
                        className="primary-cta rounded-lg px-2.5 py-1 text-[11px] font-medium text-white cursor-pointer"
                      >
                        {zh ? '请求授权' : 'Grant'}
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() =>
                        postCommand({ type: 'openPermissionSettings', screen: perm.screen })
                      }
                      className="rounded-lg border border-white/[0.08] bg-white/[0.04] p-1 text-zinc-400 hover:text-white transition cursor-pointer"
                      title={zh ? '打开系统设置' : 'Open System Settings'}
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>

          {/* LaunchAgent Service Card */}
          <div className="obsidian-card rounded-2xl p-5 space-y-3.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2.5">
                <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-sky-500/15 border border-sky-400/25 text-sky-300">
                  <ServerCog className="h-4 w-4" />
                </div>
                <div>
                  <h3 className="text-sm font-semibold text-white">
                    {zh ? '开机自启后台服务 (LaunchAgent)' : 'Background Service'}
                  </h3>
                  <p className="text-[11px] font-mono-num text-zinc-400">
                    {service.state}
                    {service.pid ? ` · PID ${service.pid}` : ''}
                  </p>
                </div>
              </div>
              <StatusDot tone={service.running ? 'emerald' : 'zinc'} pulse={service.running} />
            </div>

            <div className="flex items-center justify-between gap-2 text-xs">
              <div className="flex items-center gap-3">
                <label className="inline-flex items-center gap-1.5 text-zinc-400">
                  <span>{zh ? '无服务器' : 'Direct only'}</span>
                  <Switch
                    size="sm"
                    checked={service.serverless}
                    onChange={(serverless) =>
                      postCommand({ type: 'serviceAction', action: 'refresh', serverless })
                    }
                  />
                </label>
                <input
                  type="text"
                  value={servicePort}
                  onChange={(e) => setServicePort(e.target.value)}
                  className="w-18 rounded-lg border border-white/[0.08] bg-[#0B0D14] px-2 py-1 text-center font-mono-num text-xs text-white focus:border-indigo-400/50 focus:outline-none"
                />
              </div>

              <div className="flex items-center gap-1.5">
                {!service.installed ? (
                  <button
                    type="button"
                    onClick={() =>
                      postCommand({
                        type: 'serviceAction',
                        action: 'install',
                        serverless: service.serverless,
                        port: servicePort,
                      })
                    }
                    className="primary-cta inline-flex items-center gap-1 rounded-lg px-3 py-1.5 text-xs font-medium text-white cursor-pointer"
                  >
                    <Play className="h-3 w-3" />
                    <span>{zh ? '安装并启动' : 'Install'}</span>
                  </button>
                ) : (
                  <>
                    <button
                      type="button"
                      onClick={() => postCommand({ type: 'serviceAction', action: 'start' })}
                      className="rounded-lg border border-white/[0.08] bg-white/[0.05] px-2.5 py-1 text-xs text-zinc-200 hover:bg-white/[0.1] cursor-pointer"
                    >
                      {service.running ? (zh ? '重启' : 'Restart') : zh ? '启动' : 'Start'}
                    </button>
                    <button
                      type="button"
                      onClick={() => postCommand({ type: 'serviceAction', action: 'stop' })}
                      className="rounded-lg border border-white/[0.08] bg-white/[0.04] p-1.5 text-zinc-300 hover:bg-white/[0.1] cursor-pointer"
                      title={zh ? '停止' : 'Stop'}
                    >
                      <Square className="h-3 w-3" />
                    </button>
                    <button
                      type="button"
                      onClick={() => postCommand({ type: 'serviceAction', action: 'uninstall' })}
                      className="rounded-lg border border-rose-500/20 bg-rose-500/10 px-2.5 py-1 text-xs text-rose-300 hover:bg-rose-500/20 cursor-pointer"
                    >
                      {zh ? '卸载' : 'Remove'}
                    </button>
                  </>
                )}
              </div>
            </div>
          </div>
        </div>
      </div>

      {/* Trusted Devices Section */}
      <section className="space-y-3">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <span className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
              {zh ? '受信任的主控设备' : 'Trusted Controllers'}
            </span>
            <span className="font-mono-num text-[11px] text-zinc-500">{trusted.length}</span>
          </div>
          <button
            type="button"
            onClick={onOpenAddTrusted}
            className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.09] bg-white/[0.04] px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-white/[0.09] transition cursor-pointer"
          >
            <Plus className="h-3.5 w-3.5 text-indigo-400" />
            <span>{zh ? '添加受信任设备' : 'Add Trusted'}</span>
          </button>
        </div>

        {trusted.length > 0 ? (
          <div className="space-y-2.5">
            {trusted.map((dev) => {
              const open = expandedTrusted === dev.deviceId;
              return (
                <div key={dev.deviceId} className="obsidian-card rounded-2xl p-4 space-y-3">
                  <div className="flex items-center justify-between gap-3">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="text-sm font-semibold text-white">{dev.name}</span>
                        {dev.paired && (
                          <span className="rounded-md bg-emerald-500/15 border border-emerald-400/25 px-1.5 py-0.5 text-[10px] font-medium text-emerald-300">
                            {zh ? '已配对' : 'Paired'}
                          </span>
                        )}
                      </div>
                      <div className="mt-0.5 text-[11.5px] font-mono-num text-zinc-400">
                        {dev.formattedId} · <span className="font-sans text-zinc-500">{dev.trustedSince}</span>
                      </div>
                    </div>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() => setExpandedTrusted(open ? null : dev.deviceId)}
                        className="rounded-xl border border-white/[0.09] bg-white/[0.05] px-3 py-1.5 text-xs text-zinc-200 hover:bg-white/[0.1] transition cursor-pointer"
                      >
                        {zh ? '权限' : 'Permissions'} ({dev.grants.length})
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          postCommand({ type: 'removeTrusted', deviceId: dev.deviceId })
                        }
                        className="rounded-xl p-1.5 text-zinc-500 hover:bg-rose-500/15 hover:text-rose-300 transition cursor-pointer"
                      >
                        <Trash2 className="h-4 w-4" />
                      </button>
                    </div>
                  </div>

                  {open && (
                    <div className="pt-3 border-t border-white/[0.06] flex flex-wrap gap-1.5">
                      {ALL_CAPS.map((cap) => {
                        const on = dev.grants.includes(cap.id);
                        return (
                          <button
                            key={cap.id}
                            type="button"
                            onClick={() =>
                              postCommand({
                                type: 'updateTrustedGrants',
                                deviceId: dev.deviceId,
                                grants: toggleCap(dev.grants, cap.id),
                              })
                            }
                            className={`rounded-lg border px-2.5 py-1 text-xs font-medium transition cursor-pointer ${
                              on
                                ? 'border-indigo-400/35 bg-indigo-500/18 text-indigo-200'
                                : 'border-white/[0.07] bg-white/[0.03] text-zinc-500 hover:text-zinc-300'
                            }`}
                          >
                            {zh ? cap.zh : cap.en}
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        ) : (
          <div className="obsidian-card rounded-2xl p-6 text-center text-xs text-zinc-500">
            {zh
              ? '暂无受信任设备。对方通过 Ed25519 公钥配对后即可免密直连本机。'
              : 'No trusted controllers yet.'}
          </div>
        )}
      </section>
    </div>
  );
}
