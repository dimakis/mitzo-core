import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles/tokens.css';
import './styles/base.css';
import { App } from './App';
import { startPush } from './native/push';
import { initTheme } from './theme';

initTheme();
// The phone app only; it does nothing in a browser.
startPush().catch((error: unknown) =>
  console.warn('[mitzo] push did not start', { stage: 'push_start', error: String(error) }),
);

const root = document.getElementById('root');
if (!root) throw new Error('index.html has no #root');
createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
