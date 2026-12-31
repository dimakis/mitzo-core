// More, from today's pages/MoreView.tsx: the places that have no tab of their
// own, and signing out. A place is here once its screen is in this client.

import { Link } from 'react-router-dom';
import { Icon, type IconName } from '../components/chat/Icon';
import { Page } from '../components/Page';
import { describeRefusal } from '../data/refusals';
import { useSession } from '../data/store';
import '../styles/more.css';

const GROUPS: { title: string; items: [label: string, to: string, icon: IconName][] }[] = [
  {
    title: 'Workspace',
    items: [
      ['Pipelines', '/pipelines', 'agents'],
      ['Accounts and usage', '/accounts', 'connections'],
    ],
  },
  {
    title: 'Preferences',
    items: [
      ['Settings', '/settings', 'settings'],
      ['Devices', '/devices', 'devices'],
    ],
  },
];

export function More() {
  const auth = useSession((s) => s.auth);
  const signOut = useSession((s) => s.signOut);
  const refusal = useSession((s) => s.signOutRefusal);
  const refused = refusal && describeRefusal(refusal);
  return (
    <Page title="More" description="Your tools and preferences." className="more-page">
      {GROUPS.map(({ title, items }) => (
        <section className="more-group" key={title} aria-label={title}>
          <h2>{title}</h2>
          <div className="access-row-group">
            {items.map(([label, to, icon]) => (
              <Link className="more-link" key={to} to={to}>
                <span className="more-link-icon">
                  <Icon name={icon} />
                </span>
                <span>{label}</span>
                <span className="more-link-chevron">
                  <Icon name="forward" size={16} />
                </span>
              </Link>
            ))}
          </div>
        </section>
      ))}
      {refused && (
        <p className="chat-status-message chat-status-message--error" role="alert">
          {refused.text} {refused.next}
        </p>
      )}
      {auth.state === 'signed_in' && (
        <p className="more-signed-in">
          Signed in as {auth.device} until {new Date(auth.expiresAt).toLocaleString()}.
        </p>
      )}
      <button type="button" className="workspace-text-link" onClick={() => void signOut()}>
        Sign out
      </button>
    </Page>
  );
}
