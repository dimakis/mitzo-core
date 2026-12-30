// What a wide window shows beside the screen, from today's
// components/DesktopShell.tsx and WorkspaceNav.tsx: the navigation, and the chat
// list while a chat is shown. Both fold and are resized, and stay as left.
// Navigation has this client's screens only.

import { useEffect, useState } from 'react';
import { Link, useLocation } from 'react-router-dom';
import { needsYouCount, useNeedsYou } from '../../data/needs-you/store';
import { Icon, type IconName } from '../chat/Icon';
import { MitzoBrand } from '../shell';
import { ChatPanel } from './ChatPanel';
import { decodeWidths, DEFAULT_WIDTHS, fitPanels, LIMITS, widest, type Panel } from './panels';
import { ResizeDivider } from './ResizeDivider';
import { useLayoutPreference } from './useLayoutPreference';
import '../../styles/chat-shared.css';
import '../../styles/desktop.css';

/** Each screen's place in the navigation, and the paths that are its. */
const SCREENS: { label: string; icon: IconName; to: string; paths: RegExp }[] = [
  { label: 'Needs you', icon: 'needsYou', to: '/needs-you', paths: /^\/needs-you$/ },
  { label: 'Chats', icon: 'chats', to: '/', paths: /^\/($|new$|chats\/)/ },
  { label: 'Work', icon: 'work', to: '/work', paths: /^\/work($|\/)/ },
  { label: 'Pipelines', icon: 'agents', to: '/pipelines', paths: /^\/pipelines($|\/)/ },
];

function DesktopNav() {
  const { pathname } = useLocation();
  const waiting = useNeedsYou(needsYouCount);
  return (
    <nav className="workspace-nav" aria-label="Main navigation">
      {SCREENS.map(({ label, icon, to, paths }) => {
        const active = paths.test(pathname);
        return (
          <Link
            key={to}
            to={to}
            title={label}
            aria-current={active ? 'page' : undefined}
            className={`workspace-nav-link${active ? ' workspace-nav-link--active' : ''}`}
          >
            <Icon name={icon} />
            <span className="workspace-nav-label">{label}</span>
            {to === '/needs-you' && waiting > 0 && (
              <span className="workspace-nav-count" aria-label={`${waiting} waiting`}>
                {waiting}
              </span>
            )}
          </Link>
        );
      })}
    </nav>
  );
}

const folded = (raw: string) => raw === 'true';

export function DesktopSide() {
  const { pathname } = useLocation();
  const chatShown = /^\/(new$|chats\/)/.test(pathname);
  const [railFolded, setRailFolded, railKept] = useLayoutPreference(
    'mitzo-navigation-collapsed',
    false,
    folded,
  );
  const [chatsFolded, setChatsFolded, chatsKept] = useLayoutPreference(
    'mitzo-conversations-collapsed',
    false,
    folded,
  );
  const [preferred, setPreferred, widthsKept] = useLayoutPreference(
    'mitzo-desktop-panel-widths',
    DEFAULT_WIDTHS,
    decodeWidths,
  );
  const [available, setAvailable] = useState(() => window.innerWidth);
  useEffect(() => {
    const measure = () => setAvailable(window.innerWidth);
    window.addEventListener('resize', measure);
    return () => window.removeEventListener('resize', measure);
  }, []);

  const modes = {
    navigation: railFolded ? 'collapsed' : 'expanded',
    conversations: !chatShown ? 'absent' : chatsFolded ? 'collapsed' : 'expanded',
  } as const;
  const widths = fitPanels(preferred, modes, available);
  // The others keep the width they have now, not the one they had room for before.
  const resize = (panel: Panel, value: number) =>
    setPreferred({
      navigation: modes.navigation === 'expanded' ? widths.navigation : preferred.navigation,
      conversations:
        modes.conversations === 'expanded' ? widths.conversations : preferred.conversations,
      [panel]: value,
    });
  const divider = (panel: Panel) =>
    modes[panel] === 'expanded' && (
      <ResizeDivider
        label={`Resize ${panel}`}
        value={widths[panel]}
        min={LIMITS[panel].min}
        max={widest(panel, widths, modes, available)}
        onChange={(value) => resize(panel, value)}
        onReset={() => resize(panel, LIMITS[panel].default)}
      />
    );

  return (
    <>
      <aside
        className={`workspace-rail${railFolded ? ' workspace-rail--collapsed' : ''}`}
        style={{ width: widths.navigation }}
      >
        <div className="workspace-rail-heading">
          <MitzoBrand compact={railFolded} />
        </div>
        <div className="workspace-rail-controls">
          <button
            type="button"
            className="workspace-rail-toggle"
            aria-label={railFolded ? 'Expand navigation' : 'Collapse navigation'}
            title={railFolded ? 'Expand navigation' : 'Collapse navigation'}
            aria-expanded={!railFolded}
            onClick={() => setRailFolded(!railFolded)}
          >
            <Icon name="panel" />
          </button>
        </div>
        <DesktopNav />
        {!(railKept && chatsKept && widthsKept) && (
          <p role="status" className="layout-storage-notice">
            Layout changes apply for this tab; browser storage is unavailable.
          </p>
        )}
      </aside>
      {divider('navigation')}
      {chatShown && (
        <>
          <div
            className={`desktop-sidebar${chatsFolded ? ' desktop-sidebar--collapsed' : ''}`}
            style={{ width: widths.conversations }}
          >
            <button
              type="button"
              className="desktop-collapse-btn"
              aria-label={chatsFolded ? 'Show conversations' : 'Hide conversations'}
              title={chatsFolded ? 'Show conversations' : 'Hide conversations'}
              aria-expanded={!chatsFolded}
              onClick={() => setChatsFolded(!chatsFolded)}
            >
              <Icon name={chatsFolded ? 'panelLeft' : 'panelLeftClose'} size={16} />
            </button>
            {!chatsFolded && <ChatPanel />}
          </div>
          {divider('conversations')}
        </>
      )}
    </>
  );
}
