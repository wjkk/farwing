export interface WebToast {
  message: string;
  isError: boolean;
  ageMs: number;
}

export interface WebServerState {
  configured: boolean;
  origin: string;
  fingerprint: string;
  busy: boolean;
  probeOutput: string | null;
  probeSha256: string | null;
  devicesLoading: boolean;
  devicesError: string | null;
  powerBusy: boolean;
}

export interface WebAccount {
  userId: string;
  username: string;
}

export interface WebServerDevice {
  deviceId: string;
  formattedId: string;
  alias: string;
  platform: string;
  platformLabel: string;
  online: boolean;
  statusLabel: string;
  versionName: string;
  supportWol: boolean;
  capabilities: string[];
  granted: string[];
  shared: boolean;
  hasUnlock: boolean;
  unlockAuto: boolean;
}

export interface WebLanHost {
  name: string;
  deviceId: string;
  formattedId: string;
  address: string;
  platform: string;
  platformLabel: string;
  hasUnlock: boolean;
  unlockAuto: boolean;
}

export interface WebLanState {
  scanning: boolean;
  error: string | null;
  hosts: WebLanHost[];
}

export interface WebRecent {
  key: string;
  address: string;
  hostName: string;
  remark: string;
  deviceId: string;
  formattedId: string;
  platform: string;
  pinned: boolean;
  favorite: boolean;
  trusted: boolean;
  lastConnected: number;
  lastConnectedLabel: string;
  wolMac: string;
  wolIp: string;
  wolPrefix: number;
  unlockKey: string;
  hasUnlock: boolean;
  unlockAuto: boolean;
}

export interface WebLocalDevice {
  name: string;
  deviceId: string;
  formattedId: string;
  publicKey: string;
  localIps: string[];
  directPort: string;
}

export interface WebCapOption {
  id: string;
  label: string;
}

export interface WebAccessState {
  enabled: boolean;
  saving: boolean;
  mode: 'password' | 'confirmation' | 'password_confirmation';
  passwords: 'random' | 'custom' | 'both';
  rotation: 'after-visit' | '6h' | '1d' | '7d' | 'never';
  code: string;
  hasCustomCode: boolean;
  connectId: string;
  shareText: string;
  grants: string[];
  offeredCaps: WebCapOption[];
  saveError: string | null;
  error: string | null;
}

export interface WebPendingRequest {
  id: string;
  token: string;
  name: string;
  deviceId: string;
  formattedId: string;
  pairing: string | null;
  control: boolean;
  responding: boolean;
}

export interface WebHostState {
  running: boolean;
  starting: boolean;
  connected: boolean;
  modeLabel: string;
  listeningPort: number | null;
  codecsLabel: string;
  presenceLabel: string;
  lastError: string | null;
  serverless: boolean;
  hostPort: string;
  access: WebAccessState | null;
  pendingRequest: WebPendingRequest | null;
}

export interface WebTrusted {
  deviceId: string;
  formattedId: string;
  name: string;
  publicKey: string;
  grants: string[];
  paired: boolean;
  trustedSince: string;
  lastSeen: string;
}

export interface WebTccState {
  screenRecording: boolean;
  accessibility: boolean;
}

export interface WebServiceState {
  installed: boolean;
  loaded: boolean;
  running: boolean;
  pid: number | null;
  label: string;
  plistPath: string;
  state: string;
  serverless: boolean;
  port: string;
}

export interface WebLocalRecord {
  timestamp: number;
  endedAt: number;
  when: string;
  duration: string;
  targetKey: string;
  targetLabel: string;
  deviceId: string;
  platform: string;
  hostName: string;
  mode: string;
  modeLabel: string;
  authMode: string;
  authLabel: string;
  outcome: string;
  outcomeKind: 'open' | 'warn' | 'error' | 'ok';
}

export interface WebRecordFile {
  name: string;
  count: number;
  bytes: string;
  upload: boolean;
  outcome: string;
  ok: boolean;
}

export interface WebServerConnectionRecord {
  id: number;
  startedAt: number;
  endedAt: number;
  controller: string;
  controllerDeviceId: string;
  controllerPlatform: string;
  hostName: string;
  hostDeviceId: string;
  hostPlatform: string;
  isIncoming: boolean;
  when: string;
  timeRange: string;
  duration: string;
  outcome: string;
  outcomeKind: 'open' | 'warn' | 'error' | 'ok';
  endReason: string;
  meta: string;
  direct: boolean;
  path: string;
  source: string;
  bytes: string;
  picture: string;
  rttMs: number;
  stalls: number;
  reconnects: number;
  controlLabel: string;
  camera: boolean;
  files: WebRecordFile[];
  moreFiles: number;
  ports: string[];
}

export interface WebAccountEvent {
  id: number;
  at: number;
  kindLabel: string;
  when: string;
  detail: string;
  actor: string;
  ip: string;
  ok: boolean;
}

export interface WebRecordsState {
  loading: boolean;
  error: string | null;
  local: WebLocalRecord[];
  serverConnections: WebServerConnectionRecord[];
  serverEvents: WebAccountEvent[];
  moreConnections: boolean;
  moreEvents: boolean;
}

export interface WebPrefs {
  directAddress: string;
  authMode: 'code' | 'key' | 'ask';
  minimizeToTray: boolean;
  swapCmdCtrl: boolean;
  invertScroll: boolean;
  relativeMouse: boolean;
  defaultCodec: string;
  defaultQuality: string;
}

export interface WebDiagState {
  running: boolean;
  output: string | null;
  exporting: boolean;
  exportProgress: number;
  exportStage: string;
  exportPath: string | null;
  exportError: string | null;
}

export interface WebState {
  version: string;
  arch: string;
  lang: 'auto' | 'zh' | 'en';
  effectiveLang: 'zh' | 'en';
  toast: WebToast | null;
  server: WebServerState;
  account: WebAccount | null;
  serverDevices: WebServerDevice[];
  sharedDevices: WebServerDevice[];
  lan: WebLanState;
  recents: WebRecent[];
  localDevice: WebLocalDevice | null;
  host: WebHostState;
  trusted: WebTrusted[];
  tcc: WebTccState;
  service: WebServiceState;
  records: WebRecordsState;
  prefs: WebPrefs;
  diag: WebDiagState;
}

declare global {
  interface Window {
    __farwingState?: (state: WebState) => void;
    webkit?: {
      messageHandlers?: {
        farwing?: {
          postMessage: (msg: string) => void;
        };
      };
    };
  }
}

export function postCommand(cmd: Record<string, unknown>): void {
  const handler = window.webkit?.messageHandlers?.farwing;
  if (handler) {
    handler.postMessage(JSON.stringify(cmd));
  }
}

export function startWindowDrag(): void {
  window.webkit?.messageHandlers?.farwing?.postMessage('__drag');
}

export function zoomWindow(): void {
  window.webkit?.messageHandlers?.farwing?.postMessage('__zoom');
}
