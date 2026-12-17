import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowDownLeft,
  ArrowUpRight,
  ChevronDown,
  Clock,
  Download,
  FileText,
  Network,
  Play,
  RefreshCw,
  Search,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  Upload,
} from 'lucide-react';
import {
  WebAccountEvent,
  WebLocalRecord,
  WebServerConnectionRecord,
  WebState,
  postCommand,
} from '../types';
import { PlatformBadge, SegmentedControl } from '../components/Primitives';

type RecTab = 'connections' | 'local' | 'events';
type ConnFilter = 'all' | 'outgoing' | 'incoming' | 'issues';
type LocalFilter = 'all' | 'ok' | 'issues';
type EventFilter = 'all' | 'failed';

function dayBucket(unixSeconds: number, zh: boolean): string {
  if (!unixSeconds || unixSeconds <= 0) return zh ? '更早' : 'Earlier';
  const now = new Date();
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime() / 1000;
  const yesterdayStart = todayStart - 86400;
  const weekStart = todayStart - 6 * 86400;
  if (unixSeconds >= todayStart) return zh ? '今天' : 'Today';
  if (unixSeconds >= yesterdayStart) return zh ? '昨天' : 'Yesterday';
  if (unixSeconds >= weekStart) return zh ? '近 7 天' : 'Last 7 Days';
  return zh ? '更早' : 'Earlier';
}

function groupByDay<T>(
  items: T[],
  getTs: (item: T) => number,
  zh: boolean,
): Array<{ label: string; items: T[] }> {
  const order: string[] = [];
  const map = new Map<string, T[]>();
  for (const item of items) {
    const label = dayBucket(getTs(item), zh);
    if (!map.has(label)) {
      order.push(label);
      map.set(label, []);
    }
    map.get(label)!.push(item);
  }
  return order.map((label) => ({ label, items: map.get(label)! }));
}

function outcomeBadgeClass(kind: 'open' | 'warn' | 'error' | 'ok'): string {
  if (kind === 'open') {
    return 'border-emerald-400/30 bg-emerald-500/15 text-emerald-300';
  }
  if (kind === 'warn') {
    return 'border-amber-400/30 bg-amber-500/15 text-amber-300';
  }
  if (kind === 'error') {
    return 'border-rose-400/30 bg-rose-500/15 text-rose-300';
  }
  return 'border-white/[0.08] bg-white/[0.04] text-zinc-300';
}

export function RecordsPage({
  state,
  onOpenServerModal,
}: {
  state: WebState;
  onOpenServerModal: () => void;
}) {
  const zh = state.effectiveLang === 'zh';
  const signedIn = !!state.account;
  const localDeviceId = state.localDevice?.deviceId || '';

  const [tab, setTab] = useState<RecTab>(signedIn ? 'connections' : 'local');
  const userPickedTab = useRef(false);

  const [query, setQuery] = useState('');
  const [connFilter, setConnFilter] = useState<ConnFilter>('all');
  const [localFilter, setLocalFilter] = useState<LocalFilter>('all');
  const [eventFilter, setEventFilter] = useState<EventFilter>('all');
  const [expandedConnId, setExpandedConnId] = useState<number | null>(null);
  const [expandedLocalKey, setExpandedLocalKey] = useState<string | null>(null);
  const [confirmClearLocal, setConfirmClearLocal] = useState(false);

  // Sync default tab once account state hydrates
  useEffect(() => {
    if (!userPickedTab.current) {
      setTab(signedIn ? 'connections' : 'local');
    }
  }, [signedIn]);

  // Auto-load cloud records when visiting cloud tabs
  useEffect(() => {
    if (!signedIn) return;
    if (
      tab === 'connections' &&
      state.records.serverConnections.length === 0 &&
      !state.records.loading
    ) {
      postCommand({ type: 'loadRecords', tab: 'connections', more: false, refresh: false });
    }
    if (
      tab === 'events' &&
      state.records.serverEvents.length === 0 &&
      !state.records.loading
    ) {
      postCommand({ type: 'loadRecords', tab: 'events', more: false, refresh: false });
    }
  }, [tab, signedIn]);

  const q = query.trim().toLowerCase();
  const matchesQuery = (...fields: Array<string | undefined>) =>
    !q || fields.some((f) => f && f.toLowerCase().includes(q));

  const filteredConnections = useMemo(() => {
    return state.records.serverConnections.filter((rec) => {
      if (connFilter === 'outgoing' && rec.isIncoming) return false;
      if (connFilter === 'incoming' && !rec.isIncoming) return false;
      if (connFilter === 'issues' && rec.outcomeKind !== 'error' && rec.outcomeKind !== 'warn') {
        return false;
      }
      return matchesQuery(
        rec.hostName,
        rec.controller,
        rec.path,
        rec.meta,
        rec.source,
        rec.bytes,
        rec.outcome,
        rec.endReason,
      );
    });
  }, [state.records.serverConnections, connFilter, q]);

  const filteredLocal = useMemo(() => {
    return state.records.local.filter((rec) => {
      if (localFilter === 'ok' && rec.outcomeKind !== 'ok' && rec.outcomeKind !== 'open') {
        return false;
      }
      if (localFilter === 'issues' && rec.outcomeKind !== 'error' && rec.outcomeKind !== 'warn') {
        return false;
      }
      return matchesQuery(
        rec.hostName,
        rec.targetLabel,
        rec.modeLabel,
        rec.authLabel,
        rec.outcome,
      );
    });
  }, [state.records.local, localFilter, q]);

  const filteredEvents = useMemo(() => {
    return state.records.serverEvents.filter((ev) => {
      if (eventFilter === 'failed' && ev.ok) return false;
      return matchesQuery(ev.kindLabel, ev.detail, ev.actor, ev.ip);
    });
  }, [state.records.serverEvents, eventFilter, q]);

  const connGroups = useMemo(
    () => groupByDay(filteredConnections, (r) => r.startedAt, zh),
    [filteredConnections, zh],
  );
  const localGroups = useMemo(
    () => groupByDay(filteredLocal, (r) => r.timestamp, zh),
    [filteredLocal, zh],
  );
  const eventGroups = useMemo(
    () => groupByDay(filteredEvents, (e) => e.at, zh),
    [filteredEvents, zh],
  );

  // Quick live quality summary for cloud sessions
  const avgRtt = useMemo(() => {
    const withRtt = state.records.serverConnections.filter((r) => r.rttMs > 0);
    if (withRtt.length === 0) return null;
    const sum = withRtt.reduce((acc, r) => acc + r.rttMs, 0);
    return Math.round(sum / withRtt.length);
  }, [state.records.serverConnections]);

  const selectTab = (next: RecTab) => {
    userPickedTab.current = true;
    setTab(next);
    setConfirmClearLocal(false);
  };

  const renderServerConnectionRow = (rec: WebServerConnectionRecord) => {
    const expanded = expandedConnId === rec.id;
    const canReconnect =
      !rec.isIncoming &&
      !!rec.hostDeviceId &&
      (!localDeviceId || rec.hostDeviceId !== localDeviceId);

    const primaryTitle = rec.isIncoming ? rec.controller : rec.hostName;

    return (
      <div
        key={rec.id}
        className={`rounded-2xl border transition overflow-hidden ${
          expanded
            ? 'border-indigo-400/28 bg-[#141724]/95 shadow-[0_10px_30px_rgba(0,0,0,0.4)]'
            : 'obsidian-card hover:border-white/[0.12]'
        }`}
      >
        <div
          role="button"
          tabIndex={0}
          onClick={() => setExpandedConnId(expanded ? null : rec.id)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              setExpandedConnId(expanded ? null : rec.id);
            }
          }}
          className="px-4 py-3.5 flex items-center justify-between gap-3 cursor-pointer"
        >
          <div className="flex items-center gap-3 min-w-0 flex-1">
            {/* Direction badge */}
            <div
              className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border ${
                rec.isIncoming
                  ? 'border-emerald-400/25 bg-emerald-500/12 text-emerald-300'
                  : 'border-indigo-400/25 bg-indigo-500/12 text-indigo-300'
              }`}
              title={rec.isIncoming ? (zh ? '呼入本机' : 'Incoming') : zh ? '我发起的远控' : 'Outgoing'}
            >
              {rec.isIncoming ? (
                <ArrowDownLeft className="h-4 w-4" />
              ) : (
                <ArrowUpRight className="h-4 w-4" />
              )}
            </div>

            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2 flex-wrap">
                <span className="truncate text-[14px] font-semibold text-white">
                  {primaryTitle}
                </span>
                <span
                  className={`rounded-md border px-1.5 py-0.2 text-[10px] font-medium ${
                    rec.isIncoming
                      ? 'border-emerald-400/20 bg-emerald-500/10 text-emerald-300'
                      : 'border-white/[0.08] bg-white/[0.04] text-zinc-400'
                  }`}
                >
                  {rec.isIncoming ? (zh ? '连入本机' : 'Incoming') : zh ? '远控' : 'Outgoing'}
                </span>
                {rec.path && (
                  <span
                    className={`rounded-md border px-1.5 py-0.2 text-[10px] font-medium ${
                      rec.direct
                        ? 'border-sky-400/25 bg-sky-500/12 text-sky-300'
                        : 'border-white/[0.07] bg-white/[0.03] text-zinc-400'
                    }`}
                  >
                    {rec.path}
                  </span>
                )}
              </div>

              <div className="mt-1 flex items-center gap-1.5 text-[11.5px] text-zinc-400 flex-wrap">
                <span>{rec.when}</span>
                {rec.bytes && (
                  <>
                    <span className="text-zinc-600">·</span>
                    <span className="font-mono-num text-zinc-300">{rec.bytes}</span>
                  </>
                )}
                {rec.files.length > 0 && (
                  <>
                    <span className="text-zinc-600">·</span>
                    <span className="inline-flex items-center gap-1 text-indigo-300">
                      <FileText className="h-3 w-3" />
                      <span>
                        {rec.files.length + rec.moreFiles} {zh ? '个文件' : 'files'}
                      </span>
                    </span>
                  </>
                )}
                {!rec.bytes && rec.meta && (
                  <>
                    <span className="text-zinc-600">·</span>
                    <span className="truncate">{rec.meta}</span>
                  </>
                )}
              </div>
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <span
              className={`rounded-full border px-2.5 py-0.5 text-[11px] font-medium font-mono-num ${outcomeBadgeClass(
                rec.outcomeKind,
              )}`}
            >
              {rec.outcome}
            </span>

            {canReconnect && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  postCommand({ type: 'connectServerDevice', deviceId: rec.hostDeviceId });
                }}
                className="inline-flex items-center gap-1 rounded-xl border border-indigo-400/25 bg-indigo-500/14 px-2.5 py-1 text-[11.5px] font-medium text-indigo-200 hover:bg-indigo-500/25 hover:text-white transition cursor-pointer"
              >
                <Play className="h-3 w-3 fill-current" />
                <span>{zh ? '再连' : 'Reconnect'}</span>
              </button>
            )}

            <ChevronDown
              className={`h-4 w-4 text-zinc-500 transition-transform ${
                expanded ? 'rotate-180 text-zinc-300' : ''
              }`}
            />
          </div>
        </div>

        {/* Expandable Session Telemetry Details */}
        {expanded && (
          <div className="border-t border-white/[0.06] bg-[#0B0D14]/65 px-4 py-3.5 space-y-3 text-xs">
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-x-6 gap-y-2">
              <DetailRow label={zh ? '主控 → 被控' : 'Session'} value={`${rec.controller} → ${rec.hostName}`} />
              <DetailRow label={zh ? '起止时间' : 'Time'} value={rec.timeRange || rec.when} mono />
              {rec.picture && (
                <DetailRow label={zh ? '画面与网络' : 'Quality'} value={rec.picture} mono />
              )}
              {rec.path && <DetailRow label={zh ? '传输路径' : 'Route'} value={rec.path} />}
              {rec.controlLabel && (
                <DetailRow
                  label={zh ? '操控模式' : 'Control'}
                  value={
                    rec.camera
                      ? `${rec.controlLabel} · ${zh ? '已查看摄像头' : 'Camera viewed'}`
                      : rec.controlLabel
                  }
                />
              )}
              {rec.source && <DetailRow label={zh ? '连接来源' : 'Source'} value={rec.source} mono />}
              {rec.endReason && (
                <DetailRow label={zh ? '结束原因' : 'Ended'} value={rec.endReason} />
              )}
              {rec.meta && <DetailRow label={zh ? '会话摘要' : 'Summary'} value={rec.meta} />}
            </div>

            {rec.ports.length > 0 && (
              <div className="pt-2 border-t border-white/[0.05] flex items-center gap-2 flex-wrap">
                <span className="inline-flex items-center gap-1 text-[11px] text-zinc-500">
                  <Network className="h-3 w-3" />
                  <span>{zh ? '端口转发' : 'Forwarded Ports'}</span>
                </span>
                {rec.ports.map((p) => (
                  <span
                    key={p}
                    className="rounded-md border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 font-mono-num text-[11px] text-zinc-300"
                  >
                    {p}
                  </span>
                ))}
              </div>
            )}

            {rec.files.length > 0 && (
              <div className="pt-2 border-t border-white/[0.05] space-y-1.5">
                <div className="text-[11px] text-zinc-500">{zh ? '文件传输记录' : 'File Transfers'}</div>
                <div className="space-y-1">
                  {rec.files.map((f, i) => (
                    <div
                      key={`${f.name}-${i}`}
                      className="flex items-center justify-between gap-2 rounded-lg bg-white/[0.025] px-2.5 py-1.5"
                    >
                      <div className="flex items-center gap-2 min-w-0">
                        {f.upload ? (
                          <Upload className="h-3 w-3 text-indigo-400 shrink-0" />
                        ) : (
                          <Download className="h-3 w-3 text-sky-400 shrink-0" />
                        )}
                        <span className="truncate text-zinc-200">{f.name}</span>
                        <span className="shrink-0 font-mono-num text-[11px] text-zinc-500">
                          {f.bytes}
                        </span>
                      </div>
                      <span
                        className={`shrink-0 text-[11px] ${
                          f.ok ? 'text-zinc-400' : 'text-amber-300'
                        }`}
                      >
                        {f.outcome}
                      </span>
                    </div>
                  ))}
                  {rec.moreFiles > 0 && (
                    <div className="text-[11px] text-zinc-500 pl-1">
                      {zh ? `另有 ${rec.moreFiles} 个传输记录` : `+ ${rec.moreFiles} more transfers`}
                    </div>
                  )}
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    );
  };

  const renderLocalRow = (rec: WebLocalRecord, idx: number) => {
    const rowKey = `${rec.timestamp}-${rec.targetLabel}-${idx}`;
    const expanded = expandedLocalKey === rowKey;
    const title = rec.hostName.trim() || rec.targetLabel;
    const canReconnect = Boolean(rec.targetKey || rec.deviceId || rec.targetLabel);

    return (
      <div
        key={rowKey}
        className={`group rounded-2xl border transition overflow-hidden ${
          expanded
            ? 'border-indigo-400/28 bg-[#141724]/95'
            : 'obsidian-card hover:border-white/[0.12]'
        }`}
      >
        <div
          role="button"
          tabIndex={0}
          onClick={() => setExpandedLocalKey(expanded ? null : rowKey)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              setExpandedLocalKey(expanded ? null : rowKey);
            }
          }}
          className="px-4 py-3 flex items-center justify-between gap-3 cursor-pointer"
        >
          <div className="flex items-center gap-3 min-w-0 flex-1">
            <PlatformBadge platform={rec.platform || 'windows'} online={rec.outcomeKind === 'ok' || rec.outcomeKind === 'open'} />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2 flex-wrap">
                <span className="truncate text-[14px] font-semibold text-white">{title}</span>
                <span className="rounded-md border border-white/[0.07] bg-white/[0.04] px-1.5 py-0.2 text-[10.5px] text-zinc-300">
                  {rec.modeLabel}
                </span>
                {rec.authLabel && (
                  <span className="rounded-md bg-white/[0.03] px-1.5 py-0.2 text-[10.5px] text-zinc-500">
                    {rec.authLabel}
                  </span>
                )}
              </div>
              <div className="mt-0.5 flex items-center gap-1.5 text-[11.5px] text-zinc-400 truncate">
                <span className="font-mono-num truncate">{rec.targetLabel}</span>
                <span className="text-zinc-600">·</span>
                <span className="shrink-0 text-zinc-500">{rec.when}</span>
              </div>
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <span
              className={`rounded-full border px-2.5 py-0.5 text-[11px] font-medium font-mono-num ${outcomeBadgeClass(
                rec.outcomeKind,
              )}`}
            >
              {rec.outcome}
            </span>

            {canReconnect && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  postCommand({
                    type: 'reconnectLocalRecord',
                    targetKey: rec.targetKey,
                    targetLabel: rec.targetLabel,
                    deviceId: rec.deviceId,
                  });
                }}
                className="inline-flex items-center gap-1 rounded-xl border border-indigo-400/25 bg-indigo-500/14 px-2.5 py-1 text-[11.5px] font-medium text-indigo-200 hover:bg-indigo-500/25 hover:text-white transition cursor-pointer"
              >
                <Play className="h-3 w-3 fill-current" />
                <span>{zh ? '再连' : 'Reconnect'}</span>
              </button>
            )}

            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                postCommand({
                  type: 'removeLocalRecord',
                  timestamp: rec.timestamp,
                  targetLabel: rec.targetLabel,
                });
              }}
              className="rounded-lg p-1.5 text-zinc-500 opacity-0 group-hover:opacity-100 hover:bg-rose-500/15 hover:text-rose-300 transition cursor-pointer"
              title={zh ? '删除此条记录' : 'Delete entry'}
            >
              <Trash2 className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>

        {expanded && (
          <div className="border-t border-white/[0.06] bg-[#0B0D14]/65 px-4 py-3 flex items-center justify-between gap-4 flex-wrap text-xs">
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-x-6 gap-y-1.5 flex-1">
              <DetailRow label={zh ? '目标标识' : 'Target'} value={rec.targetLabel} mono />
              <DetailRow label={zh ? '发起时间' : 'Started'} value={rec.when} mono />
              <DetailRow
                label={zh ? '连接方式' : 'Method'}
                value={`${rec.modeLabel}${rec.authLabel ? ` · ${rec.authLabel}` : ''}`}
              />
              <DetailRow
                label={zh ? '持续时长 / 结果' : 'Result'}
                value={rec.duration || rec.outcome}
                mono
              />
            </div>
            <button
              type="button"
              onClick={() =>
                postCommand({
                  type: 'removeLocalRecord',
                  timestamp: rec.timestamp,
                  targetLabel: rec.targetLabel,
                })
              }
              className="inline-flex items-center gap-1 rounded-xl border border-rose-500/20 bg-rose-500/10 px-3 py-1.5 text-xs text-rose-300 hover:bg-rose-500/20 transition cursor-pointer"
            >
              <Trash2 className="h-3.5 w-3.5" />
              <span>{zh ? '删除此条' : 'Delete'}</span>
            </button>
          </div>
        )}
      </div>
    );
  };

  return (
    <div className="space-y-5 pb-8 animate-fade-up">
      {/* Header */}
      <div className="flex items-end justify-between gap-4 flex-wrap">
        <div>
          <h1 className="text-[22px] font-semibold tracking-[-0.025em] text-white">
            {zh ? '连接记录' : 'Connection History'}
          </h1>
          <p className="mt-1 text-[13px] text-zinc-400">
            {tab === 'connections' && signedIn
              ? avgRtt
                ? zh
                  ? `查看近期远控与被控会话 · 点击任意一行展开画质/文件详情 · 平均延迟 ${avgRtt} ms`
                  : `Inspect recent sessions · Click any row for telemetry · Avg RTT ${avgRtt} ms`
                : zh
                  ? '查看近期远控与被控会话，支持一键重连和展开连接详情'
                  : 'Inspect recent sessions, reconnect in one click, or expand telemetry details'
              : tab === 'local'
                ? zh
                  ? '记录本机发起的所有直连与云端连接历史，支持一键重连或单条清理'
                  : 'History of connections launched from this Mac with one-click reconnect'
                : zh
                  ? '账号登录、设备变动与访问权限安全审计记录'
                  : 'Account sign-ins, device changes, and security audit trail'}
          </p>
        </div>

        <div className="flex items-center gap-2">
          {tab === 'local' && state.records.local.length > 0 && (
            confirmClearLocal ? (
              <div className="inline-flex items-center gap-1.5 rounded-xl border border-rose-500/30 bg-rose-500/12 px-2.5 py-1 text-xs">
                <span className="text-rose-200">{zh ? '确定清空全部？' : 'Clear all?'}</span>
                <button
                  type="button"
                  onClick={() => {
                    postCommand({ type: 'clearLocalRecords' });
                    setConfirmClearLocal(false);
                  }}
                  className="rounded-lg bg-rose-500 px-2 py-0.5 font-medium text-white hover:bg-rose-400 cursor-pointer"
                >
                  {zh ? '清空' : 'Confirm'}
                </button>
                <button
                  type="button"
                  onClick={() => setConfirmClearLocal(false)}
                  className="rounded-lg px-1.5 py-0.5 text-zinc-300 hover:text-white cursor-pointer"
                >
                  {zh ? '取消' : 'Cancel'}
                </button>
              </div>
            ) : (
              <button
                type="button"
                onClick={() => setConfirmClearLocal(true)}
                className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.08] bg-white/[0.04] px-3 py-1.5 text-xs text-zinc-300 hover:bg-rose-500/15 hover:text-rose-300 hover:border-rose-400/25 transition cursor-pointer"
              >
                <Trash2 className="h-3.5 w-3.5" />
                <span>{zh ? '清空本机记录' : 'Clear local'}</span>
              </button>
            )
          )}

          {tab !== 'local' && signedIn && (
            <button
              type="button"
              disabled={state.records.loading}
              onClick={() =>
                postCommand({ type: 'loadRecords', tab, more: false, refresh: true })
              }
              className="inline-flex items-center gap-1.5 rounded-xl border border-white/[0.08] bg-white/[0.04] px-3 py-1.5 text-xs text-zinc-200 hover:bg-white/[0.08] transition cursor-pointer disabled:opacity-50"
            >
              <RefreshCw
                className={`h-3.5 w-3.5 text-indigo-400 ${state.records.loading ? 'animate-spin' : ''}`}
              />
              <span>{zh ? '刷新' : 'Refresh'}</span>
            </button>
          )}
        </div>
      </div>

      {/* Tabs + Search */}
      <div className="flex items-center justify-between gap-3 flex-wrap">
        <SegmentedControl<RecTab>
          value={tab}
          onChange={selectTab}
          options={
            signedIn
              ? [
                  {
                    value: 'connections',
                    label: zh ? '云端会话' : 'Cloud Sessions',
                    count: state.records.serverConnections.length,
                  },
                  {
                    value: 'local',
                    label: zh ? '本机历史' : 'This Mac',
                    count: state.records.local.length,
                  },
                  {
                    value: 'events',
                    label: zh ? '安全日志' : 'Audit Log',
                    count: state.records.serverEvents.length,
                  },
                ]
              : [
                  {
                    value: 'local',
                    label: zh ? '本机历史' : 'This Mac',
                    count: state.records.local.length,
                  },
                  {
                    value: 'connections',
                    label: zh ? '云端会话' : 'Cloud Sessions',
                  },
                  {
                    value: 'events',
                    label: zh ? '安全日志' : 'Audit Log',
                  },
                ]
          }
        />

        <div className="relative w-56">
          <Search className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-zinc-500" />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={zh ? '搜索设备、IP 或状态…' : 'Search device, IP, status…'}
            className="w-full rounded-xl border border-white/[0.08] bg-white/[0.03] pl-8.5 pr-3 py-1.5 text-xs text-zinc-200 placeholder:text-zinc-500 focus:border-indigo-400/45 focus:outline-none"
          />
        </div>
      </div>

      {/* Contextual Quick Filter Chips */}
      {tab === 'connections' && signedIn && state.records.serverConnections.length > 0 && (
        <div className="flex items-center gap-1.5 flex-wrap">
          {(
            [
              { id: 'all', label: zh ? '全部会话' : 'All' },
              { id: 'outgoing', label: zh ? '我连出的' : 'Outgoing' },
              { id: 'incoming', label: zh ? '连入本机' : 'Incoming' },
              { id: 'issues', label: zh ? '异常 / 拒绝' : 'Issues' },
            ] as const
          ).map((chip) => (
            <FilterChip
              key={chip.id}
              active={connFilter === chip.id}
              label={chip.label}
              onClick={() => setConnFilter(chip.id)}
            />
          ))}
        </div>
      )}

      {tab === 'local' && state.records.local.length > 0 && (
        <div className="flex items-center gap-1.5 flex-wrap">
          {(
            [
              { id: 'all', label: zh ? '全部' : 'All' },
              { id: 'ok', label: zh ? '已连接' : 'Connected' },
              { id: 'issues', label: zh ? '取消 / 失败' : 'Cancelled / Failed' },
            ] as const
          ).map((chip) => (
            <FilterChip
              key={chip.id}
              active={localFilter === chip.id}
              label={chip.label}
              onClick={() => setLocalFilter(chip.id)}
            />
          ))}
        </div>
      )}

      {tab === 'events' && signedIn && state.records.serverEvents.length > 0 && (
        <div className="flex items-center gap-1.5 flex-wrap">
          {(
            [
              { id: 'all', label: zh ? '全部事件' : 'All Events' },
              { id: 'failed', label: zh ? '仅看失败' : 'Failures Only' },
            ] as const
          ).map((chip) => (
            <FilterChip
              key={chip.id}
              active={eventFilter === chip.id}
              label={chip.label}
              onClick={() => setEventFilter(chip.id)}
            />
          ))}
        </div>
      )}

      {state.records.error && tab !== 'local' && (
        <div className="rounded-xl border border-amber-400/25 bg-amber-500/10 px-4 py-2.5 text-xs text-amber-200 flex items-center justify-between gap-2">
          <span>{state.records.error}</span>
          <button
            type="button"
            onClick={() =>
              postCommand({ type: 'loadRecords', tab, more: false, refresh: true })
            }
            className="rounded-lg bg-amber-400/15 px-2.5 py-1 font-medium hover:bg-amber-400/25 cursor-pointer"
          >
            {zh ? '重试' : 'Retry'}
          </button>
        </div>
      )}

      {/* Unauthenticated Gate for Cloud Tabs */}
      {tab !== 'local' && !signedIn && (
        <div className="obsidian-card rounded-2xl p-10 text-center space-y-3">
          <p className="text-sm text-zinc-300">
            {zh
              ? '登录服务器账号后即可查看跨设备云端会话遥测与安全审计日志'
              : 'Sign in to view cloud session telemetry and security audit logs'}
          </p>
          <button
            type="button"
            onClick={onOpenServerModal}
            className="primary-cta rounded-xl px-4 py-2 text-xs font-medium text-white cursor-pointer"
          >
            {zh ? '前往登录' : 'Sign in'}
          </button>
        </div>
      )}

      {/* Cloud Sessions Timeline */}
      {tab === 'connections' && signedIn && (
        <div className="space-y-5">
          {connGroups.length > 0 ? (
            connGroups.map((group) => (
              <section key={group.label} className="space-y-2">
                <DayDivider label={group.label} count={group.items.length} />
                <div className="space-y-2">
                  {group.items.map(renderServerConnectionRow)}
                </div>
              </section>
            ))
          ) : (
            <div className="obsidian-card rounded-2xl p-10 text-center text-xs text-zinc-500">
              <Clock className="mx-auto mb-2 h-5 w-5 text-zinc-600" />
              {state.records.loading
                ? zh
                  ? '正在加载云端会话记录…'
                  : 'Loading cloud sessions…'
                : q || connFilter !== 'all'
                  ? zh
                    ? '当前筛选条件下没有匹配的会话'
                    : 'No sessions match the current filter'
                  : zh
                    ? '暂无云端连接会话记录'
                    : 'No cloud sessions recorded yet'}
            </div>
          )}

          {state.records.moreConnections && (
            <div className="pt-1 text-center">
              <button
                type="button"
                disabled={state.records.loading}
                onClick={() =>
                  postCommand({
                    type: 'loadRecords',
                    tab: 'connections',
                    more: true,
                    refresh: false,
                  })
                }
                className="rounded-xl border border-white/[0.08] bg-white/[0.04] px-4 py-1.5 text-xs text-zinc-300 hover:bg-white/[0.08] cursor-pointer disabled:opacity-50"
              >
                {state.records.loading
                  ? zh
                    ? '加载中…'
                    : 'Loading…'
                  : zh
                    ? '加载更多'
                    : 'Load more'}
              </button>
            </div>
          )}
        </div>
      )}

      {/* Local Connection History Timeline */}
      {tab === 'local' && (
        <div className="space-y-5">
          {localGroups.length > 0 ? (
            localGroups.map((group) => (
              <section key={group.label} className="space-y-2">
                <DayDivider label={group.label} count={group.items.length} />
                <div className="space-y-2">
                  {group.items.map((rec, i) => renderLocalRow(rec, i))}
                </div>
              </section>
            ))
          ) : (
            <div className="obsidian-card rounded-2xl p-10 text-center text-xs text-zinc-500">
              <Clock className="mx-auto mb-2 h-5 w-5 text-zinc-600" />
              {q || localFilter !== 'all'
                ? zh
                  ? '没有匹配的本机连接记录'
                  : 'No local records match the current filter'
                : zh
                  ? '暂无本机连接历史'
                  : 'No local connection records yet'}
            </div>
          )}
        </div>
      )}

      {/* Security Audit Log Timeline */}
      {tab === 'events' && signedIn && (
        <div className="space-y-5">
          {eventGroups.length > 0 ? (
            eventGroups.map((group) => (
              <section key={group.label} className="space-y-2">
                <DayDivider label={group.label} count={group.items.length} />
                <div className="space-y-2">
                  {group.items.map((ev: WebAccountEvent) => (
                    <div
                      key={ev.id}
                      className="obsidian-card rounded-2xl px-4 py-3 flex items-center justify-between gap-3"
                    >
                      <div className="flex items-center gap-3 min-w-0">
                        <div
                          className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-xl border ${
                            ev.ok
                              ? 'border-white/[0.08] bg-white/[0.03] text-zinc-400'
                              : 'border-rose-400/30 bg-rose-500/14 text-rose-300'
                          }`}
                        >
                          {ev.ok ? (
                            <ShieldCheck className="h-4 w-4" />
                          ) : (
                            <ShieldAlert className="h-4 w-4" />
                          )}
                        </div>
                        <div className="min-w-0">
                          <div className="text-[13.5px] font-medium text-white truncate">
                            {ev.kindLabel}
                          </div>
                          <div className="mt-0.5 text-[11.5px] text-zinc-400 flex items-center gap-1.5 flex-wrap">
                            <span>{ev.when}</span>
                            {ev.detail && <span>· {ev.detail}</span>}
                            {ev.actor && <span>· {ev.actor}</span>}
                            {ev.ip && <span className="font-mono-num text-zinc-500">· {ev.ip}</span>}
                          </div>
                        </div>
                      </div>
                      {!ev.ok && (
                        <span className="shrink-0 rounded-full border border-rose-400/30 bg-rose-500/15 px-2.5 py-0.5 text-[11px] font-medium text-rose-300">
                          {zh ? '失败' : 'Failed'}
                        </span>
                      )}
                    </div>
                  ))}
                </div>
              </section>
            ))
          ) : (
            <div className="obsidian-card rounded-2xl p-10 text-center text-xs text-zinc-500">
              <ShieldCheck className="mx-auto mb-2 h-5 w-5 text-zinc-600" />
              {state.records.loading
                ? zh
                  ? '正在加载安全日志…'
                  : 'Loading audit log…'
                : zh
                  ? '暂无符合条件的安全事件'
                  : 'No matching security events'}
            </div>
          )}

          {state.records.moreEvents && (
            <div className="pt-1 text-center">
              <button
                type="button"
                disabled={state.records.loading}
                onClick={() =>
                  postCommand({ type: 'loadRecords', tab: 'events', more: true, refresh: false })
                }
                className="rounded-xl border border-white/[0.08] bg-white/[0.04] px-4 py-1.5 text-xs text-zinc-300 hover:bg-white/[0.08] cursor-pointer disabled:opacity-50"
              >
                {zh ? '加载更多' : 'Load more'}
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function DayDivider({ label, count }: { label: string; count: number }) {
  return (
    <div className="flex items-center gap-2.5 pt-1">
      <span className="text-[11.5px] font-semibold tracking-wide text-zinc-400">{label}</span>
      <span className="font-mono-num text-[10.5px] text-zinc-600">{count}</span>
      <div className="h-px flex-1 bg-white/[0.05]" />
    </div>
  );
}

function FilterChip({
  active,
  label,
  onClick,
}: {
  active: boolean;
  label: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={`rounded-full border px-3 py-1 text-[11.5px] font-medium transition cursor-pointer ${
        active
          ? 'border-indigo-400/35 bg-indigo-500/18 text-indigo-200'
          : 'border-white/[0.07] bg-white/[0.025] text-zinc-400 hover:bg-white/[0.06] hover:text-zinc-200'
      }`}
    >
      {label}
    </button>
  );
}

function DetailRow({
  label,
  value,
  mono = false,
}: {
  label: string;
  value: string;
  mono?: boolean;
}) {
  return (
    <div className="flex items-baseline gap-2.5 min-w-0">
      <span className="w-20 shrink-0 text-[11px] text-zinc-500">{label}</span>
      <span className={`text-zinc-200 break-all ${mono ? 'font-mono-num text-[11.5px]' : ''}`}>
        {value}
      </span>
    </div>
  );
}
