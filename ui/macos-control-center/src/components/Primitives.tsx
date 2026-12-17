import React, { useEffect } from 'react';
import { X, Monitor, Laptop, Terminal } from 'lucide-react';
import { startWindowDrag, zoomWindow } from '../types';

export function DragRegion({
  className = '',
  children,
}: {
  className?: string;
  children?: React.ReactNode;
}) {
  return (
    <div
      className={className}
      onMouseDown={(e) => {
        if (e.button !== 0) return;
        const target = e.target as HTMLElement;
        if (target.closest('button, input, textarea, select, a, [data-no-drag]')) return;
        startWindowDrag();
      }}
      onDoubleClick={(e) => {
        const target = e.target as HTMLElement;
        if (target.closest('button, input, textarea, select, a, [data-no-drag]')) return;
        zoomWindow();
      }}
    >
      {children}
    </div>
  );
}

export function Switch({
  checked,
  onChange,
  disabled = false,
  accent = 'indigo',
  size = 'md',
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  accent?: 'indigo' | 'emerald';
  size?: 'sm' | 'md';
}) {
  const trackOn =
    accent === 'emerald'
      ? 'bg-emerald-500 shadow-[0_0_16px_rgba(16,185,129,0.45)]'
      : 'bg-indigo-500 shadow-[0_0_14px_rgba(99,102,241,0.4)]';
  const trackSize = size === 'sm' ? 'h-5 w-9' : 'h-6 w-11';
  const thumbSize = size === 'sm' ? 'h-3.5 w-3.5' : 'h-4.5 w-4.5';
  const translate =
    size === 'sm'
      ? checked
        ? 'translate-x-4.5'
        : 'translate-x-0.5'
      : checked
        ? 'translate-x-5.5'
        : 'translate-x-0.5';

  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative inline-flex shrink-0 items-center rounded-full border border-white/10 transition-all duration-200 focus:outline-none ${trackSize} ${
        checked ? trackOn : 'bg-white/[0.08] hover:bg-white/[0.12]'
      } ${disabled ? 'opacity-45 cursor-not-allowed' : 'cursor-pointer'}`}
    >
      <span
        className={`inline-block rounded-full bg-white shadow-sm transition-transform duration-200 ease-out ${thumbSize} ${translate}`}
      />
    </button>
  );
}

export function SegmentedControl<T extends string>({
  value,
  onChange,
  options,
  size = 'md',
}: {
  value: T;
  onChange: (next: T) => void;
  options: Array<{ value: T; label: string; count?: number }>;
  size?: 'sm' | 'md';
}) {
  return (
    <div className="inline-flex items-center gap-0.5 rounded-xl bg-white/[0.04] p-1 border border-white/[0.07]">
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange(opt.value)}
            className={`relative inline-flex items-center gap-1.5 rounded-lg font-medium transition-all cursor-pointer ${
              size === 'sm' ? 'px-2.5 py-1 text-xs' : 'px-3 py-1.5 text-[12.5px]'
            } ${
              active
                ? 'bg-white/[0.11] text-white shadow-[inset_0_1px_0_rgba(255,255,255,0.12),0_1px_3px_rgba(0,0,0,0.3)]'
                : 'text-zinc-400 hover:text-zinc-200 hover:bg-white/[0.03]'
            }`}
          >
            <span>{opt.label}</span>
            {opt.count !== undefined && (
              <span
                className={`font-mono-num text-[10.5px] px-1.5 py-0.2 rounded-full ${
                  active ? 'bg-indigo-500/25 text-indigo-200' : 'bg-white/[0.06] text-zinc-500'
                }`}
              >
                {opt.count}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}

export function StatusDot({
  tone,
  pulse = false,
}: {
  tone: 'emerald' | 'amber' | 'rose' | 'indigo' | 'zinc';
  pulse?: boolean;
}) {
  const colorMap = {
    emerald: 'bg-emerald-400 shadow-[0_0_8px_rgba(52,211,153,0.75)]',
    amber: 'bg-amber-400 shadow-[0_0_8px_rgba(251,191,36,0.7)]',
    rose: 'bg-rose-400 shadow-[0_0_8px_rgba(251,113,133,0.7)]',
    indigo: 'bg-indigo-400 shadow-[0_0_8px_rgba(129,140,248,0.75)]',
    zinc: 'bg-zinc-600',
  };
  const ringMap = {
    emerald: 'bg-emerald-400',
    amber: 'bg-amber-400',
    rose: 'bg-rose-400',
    indigo: 'bg-indigo-400',
    zinc: 'bg-zinc-500',
  };
  return (
    <span className="relative inline-flex h-2 w-2 shrink-0">
      {pulse && (
        <span
          className={`absolute inline-flex h-full w-full rounded-full opacity-55 animate-ping ${ringMap[tone]}`}
        />
      )}
      <span className={`relative inline-flex h-2 w-2 rounded-full ${colorMap[tone]}`} />
    </span>
  );
}

export function PlatformBadge({
  platform,
  online = true,
}: {
  platform: string;
  online?: boolean;
}) {
  const p = platform.toLowerCase();
  const isWin = p.includes('win');
  const isMac = p.includes('mac') || p.includes('darwin');
  const isLinux = p.includes('linux');

  const tone = !online
    ? 'bg-white/[0.04] border-white/[0.07] text-zinc-500'
    : isWin
      ? 'bg-sky-500/12 border-sky-400/25 text-sky-300'
      : isMac
        ? 'bg-indigo-500/14 border-indigo-400/25 text-indigo-300'
        : isLinux
          ? 'bg-amber-500/12 border-amber-400/25 text-amber-300'
          : 'bg-white/[0.06] border-white/[0.1] text-zinc-300';

  return (
    <div
      className={`flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border ${tone}`}
    >
      {isWin ? (
        <svg className="h-4.5 w-4.5" viewBox="0 0 24 24" fill="currentColor">
          <path d="M3 5.5L10.5 4.4V11.5H3V5.5ZM11.7 4.2L21 3V11.5H11.7V4.2ZM3 12.7H10.5V19.8L3 18.7V12.7ZM11.7 12.7H21V21L11.7 19.7V12.7Z" />
        </svg>
      ) : isMac ? (
        <Laptop className="h-4.5 w-4.5" />
      ) : isLinux ? (
        <Terminal className="h-4.5 w-4.5" />
      ) : (
        <Monitor className="h-4.5 w-4.5" />
      )}
    </div>
  );
}

export function Modal({
  open,
  onClose,
  title,
  subtitle,
  widthClass = 'max-w-md',
  children,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  subtitle?: string;
  widthClass?: string;
  children: React.ReactNode;
}) {
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  if (!open) return null;
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/68 backdrop-blur-md p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className={`animate-modal-in w-full ${widthClass} rounded-2xl border border-white/[0.11] bg-[#12141E]/96 shadow-[0_24px_80px_rgba(0,0,0,0.75),inset_0_1px_0_rgba(255,255,255,0.08)] overflow-hidden`}
      >
        <div className="flex items-start justify-between gap-3 border-b border-white/[0.06] px-5 py-4">
          <div>
            <h3 className="text-[15px] font-semibold tracking-[-0.01em] text-white">{title}</h3>
            {subtitle && <p className="mt-0.5 text-xs text-zinc-400">{subtitle}</p>}
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1.5 text-zinc-400 hover:bg-white/[0.07] hover:text-white transition cursor-pointer"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="p-5">{children}</div>
      </div>
    </div>
  );
}

export function BrandLogo({ size = 24 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 32 32" fill="none">
      <defs>
        <linearGradient id="fwLogoGrad" x1="0" y1="0" x2="32" y2="32" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#818CF8" />
          <stop offset="100%" stopColor="#4F46E5" />
        </linearGradient>
      </defs>
      <rect x="2" y="2" width="28" height="28" rx="8" fill="url(#fwLogoGrad)" />
      <path
        d="M9.5 11.2L22.5 9.5L19.8 14.3L12.6 15.2L11.6 18.2L18.2 17.4L16.2 21.2L10.6 22L9.5 11.2Z"
        fill="white"
      />
    </svg>
  );
}
