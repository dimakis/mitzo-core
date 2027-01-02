// Today's outline icons (frontend/src/components/UiIcon.tsx): one path each,
// only the ones the chat screens use.

const PATHS = {
  back: 'm14 6-6 6 6 6',
  plus: 'M12 5v14M5 12h14',
  sendPrompt: 'm12 3 8 17-8-4-8 4Zm0 0v13',
  stop: 'M7 7h10v10H7Z',
  interrupt: 'm13 2-8 12h7l-1 8 8-12h-7Z',
  forward: 'm9 6 6 6-6 6',
  down: 'm6 9 6 6 6-6',
  up: 'm6 15 6-6 6 6',
  close: 'm6 6 12 12M6 18 18 6',
  copy: 'M9 9h12v12H9ZM15 9V3H3v12h6',
  check: 'm5 12 4 4L19 6',
  edit: 'm16 3 5 5-12 12-6 1 1-6ZM14 5l5 5',
  settings: 'M4 7h16M4 17h16M8 4v6m8 4v6',
  layers: 'm12 3 10 5-10 5L2 8Zm-10 9 10 5 10-5M2 16l10 5 10-5',
  running: 'M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20M12 10a2 2 0 1 0 0 4a2 2 0 1 0 0-4',
  retry: 'M20 7v5h-5m5-5a9 9 0 1 0 1 9',
  loading: 'M20 12a8 8 0 1 1-8-8',
  more: 'M5 11h1v2H5Zm6 0h1v2h-1Zm6 0h1v2h-1Z',
  compact: 'M4 3h16M4 21h16m-8-17v6m-4-4 4 4 4-4m-4 14v-6m-4 4 4-4 4 4',
  clock: 'M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20m0 5v5l3 2',
  inbox: 'M4 4h16v16H4ZM4 14h5l2 3h2l2-3h5',
  today: 'M3 10 12 3l9 7v11h-6v-7H9v7H3Z',
  chats: 'M4 4h16v12H9l-5 4Z',
  work: 'm4 6 2 2 4-4m3 2h7M4 14l2 2 4-4m3 2h7m-7 6h7',
  connections: 'M10 13a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-2 2M14 11a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l2-2',
  devices: 'M3 4h18v16H3Zm4 4 4 4-4 4m6 0h4',
  agents: 'M8 4h8v6H8ZM4 16h6v5H4Zm10 0h6v5h-6ZM12 10v3M7 16v-3h10v3',
  panel: 'M3 4h18v16H3ZM9 4v16',
  panelLeft: 'M3 4h18v16H3ZM9 4v16m4-12 3 4-3 4',
  panelLeftClose: 'M3 4h18v16H3ZM9 4v16m7-12-3 4 3 4',
  pin: 'M16 3H8l1 7-4 4v2h6v6l2-3v-3h6v-2l-4-4Z',
  pullRequest:
    'M18 15a3 3 0 1 0 0 6a3 3 0 1 0 0-6M6 3a3 3 0 1 0 0 6a3 3 0 1 0 0-6M13 6h3a2 2 0 0 1 2 2v7M6 9v12',
  review: 'M9 3H5v18h14V3h-4M9 2h6v4H9Zm-1 12 3 3 5-6',
  right: 'M4 12h16m-6-6 6 6-6 6',
  pause: 'M6 4h4v16H6Zm8 0h4v16h-4Z',
  info: 'M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20M12 11v6m0-10h.01',
  error: 'M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20m0 5v6m0 4h.01',
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 20 }: { name: IconName; size?: number }) {
  return (
    <svg
      className="ui-icon"
      data-icon={name}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.7}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d={PATHS[name]} />
    </svg>
  );
}
