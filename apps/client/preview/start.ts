// The made-up gateway in place of the real one, for the state the shell asked
// for, before the client starts.

import { STATES, stateById } from './data/states';
import { createPreviewGateway } from './gateway';
import { setFirstPath } from './router';
import { post, tell } from './shims';

const page = document.documentElement;
const state = stateById(page.dataset.previewState);
const gateway = createPreviewGateway({ state, tell });
setFirstPath(gateway.path);

window.fetch = gateway.fetch;
Object.defineProperty(window, 'EventSource', { configurable: true, value: gateway.EventSource });

post({
  mitzoPreview: 'ready',
  state: state.id,
  states: STATES.map(({ id, label }) => ({ id, label })),
});
