// The app's navigation, from today's components/WorkspaceNav.tsx: a phone's
// tab bar, and the same places and more in a wide window's rail. A place is
// here once its screen is in this client.

import { Link, useLocation } from 'react-router-dom';
import { needsYouCount, useNeedsYou } from '../data/needs-you/store';
import { Icon, type IconName } from './chat/Icon';
import '../styles/nav.css';

interface Place {
  label: string;
  icon: IconName;
  to: string;
  /** The paths that are its own. */
  paths: RegExp;
}

const PRIMARY: Place[] = [
  { label: 'Today', icon: 'today', to: '/', paths: /^\/$/ },
  { label: 'Chats', icon: 'chats', to: '/chats', paths: /^\/(new$|(chats|rooms)($|\/))/ },
  { label: 'Inbox', icon: 'inbox', to: '/needs-you', paths: /^\/needs-you$/ },
  { label: 'Work', icon: 'work', to: '/work', paths: /^\/work($|\/)/ },
];
const PIPELINES: Place = {
  label: 'Pipelines',
  icon: 'agents',
  to: '/pipelines',
  paths: /^\/pipelines($|\/)/,
};
const SETTINGS: Place = { label: 'Settings', icon: 'settings', to: '/settings', paths: /^\/settings$/ };
const more = (paths: RegExp): Place => ({ label: 'More', icon: 'more', to: '/more', paths });

const TABS = [...PRIMARY, more(/^\/(more|pipelines|settings|accounts|devices)($|\/)/)];
const RAIL = [...PRIMARY, PIPELINES, SETTINGS, more(/^\/(more|accounts|devices)$/)];

export function MainNav({ rail = false }: { rail?: boolean }) {
  const { pathname } = useLocation();
  const waiting = useNeedsYou(needsYouCount);
  return (
    <nav className={rail ? 'workspace-nav' : 'workspace-tabs'} aria-label="Main navigation">
      {(rail ? RAIL : TABS).map(({ label, icon, to, paths }) => {
        const active = paths.test(pathname);
        return (
          <Link
            key={to}
            to={to}
            title={rail ? label : undefined}
            aria-current={active ? 'page' : undefined}
            className={`workspace-nav-link${active ? ' workspace-nav-link--active' : ''}`}
          >
            <Icon name={icon} />
            <span className="workspace-nav-label">{label}</span>
            {label === 'Inbox' && waiting > 0 && (
              <span className="notification-badge" aria-label={`${waiting} waiting`}>
                {waiting > 99 ? '99+' : waiting}
              </span>
            )}
          </Link>
        );
      })}
    </nav>
  );
}
