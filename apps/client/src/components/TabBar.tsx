// The phone's tabs (docs/app.md section 4.1): Needs you first, carrying a
// count, then Chats, Work and Pipelines.

import { NavLink } from 'react-router-dom';
import { needsYouCount, useNeedsYou } from '../data/needs-you/store';
import '../styles/tab-bar.css';

export function TabBar() {
  const count = useNeedsYou(needsYouCount);
  return (
    <nav className="tab-bar" aria-label="Tabs">
      <NavLink to="/needs-you" className="tab-bar-tab">
        Needs you
        {count > 0 && (
          <span className="tab-bar-count" aria-label={`${count} waiting`}>
            {count}
          </span>
        )}
      </NavLink>
      <NavLink to="/" end className="tab-bar-tab">
        Chats
      </NavLink>
      <NavLink to="/work" className="tab-bar-tab">
        Work
      </NavLink>
      <NavLink to="/pipelines" className="tab-bar-tab">
        Pipelines
      </NavLink>
    </nav>
  );
}
