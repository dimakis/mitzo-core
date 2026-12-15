# mitzo-client

The application's client: today's Mitzo web frontend (React 19, Vite,
TypeScript, Zustand), ported into this repository on a new data layer over the
gateway (`apps/gateway`). The gateway serves the built client from its own
origin (`client_dir` in its configuration).

This step brings the app shell and the sign-in screen. The chat screens are
ported in steps I4 and I5.

## Layout

| Path | What |
|---|---|
| `src/data/` | The data layer. No components. `gateway.ts` (plain requests), `events.ts` (the kernel's events by cursor), `refusals.ts` (display text), `store.ts` (sign-in state) |
| `src/components/`, `src/pages/` | Screens. They read the store and call its actions; they never call the gateway themselves |
| `src/styles/` | `tokens.css` (the design system, unchanged) and `base.css` (only the rules the ported screens use) |

## Rules for porting a screen

From the frontend audit of today's app:

- Carry only the CSS rules and files the screen uses (FE-07, FE-19). Each
  screen brings its own styles; nothing is loaded for a screen that is not
  shown (FE-09).
- No HTTP polling (FE-12). State comes from the kernel's events after a
  cursor, and from command receipts.
- The data layer stays out of components, so a screen has one controller and
  can have a phone and a desktop shell over it (FE-01, FE-20).
- Every refusal code and reason in the kernel's closed lists has display text;
  an unknown event type is shown as unknown and reported, never a crash.
  `src/data/closed-lists.test.ts` checks the lists against
  `schemas/client/v1` and the gateway's codes.
- Strip anything private as it is ported: this repository is public.

## Commands

```
npm ci
npm run dev        # Vite, proxying /api to a gateway on loopback (MITZO_GATEWAY_URL)
npm test           # vitest
npm run typecheck
npm run build      # dist/, for the gateway's client_dir
```

`NOTICE` records the ported code's origin and licence.
