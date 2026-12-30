// Settings, from today's pages/SettingsView.tsx. Appearance is what this
// client can change today; the others join as their owners exist.

import { ACCENTS, FONTS, THEMES, useAppearance, type Appearance } from '../appearance';
import { Page } from '../components/Page';
import '../styles/settings.css';

export function Settings() {
  const { theme, accent, font, kept, change, reset } = useAppearance();
  return (
    <Page title="Settings" description="Your preferences.">
      <section className="appearance-section">
        <h2>Appearance</h2>
        <p className="workspace-muted">Make Mitzo feel like yours. Saved on this device.</p>
        <div className="appearance-panel">
          <label className="workspace-setting">
            Theme
            <select
              value={theme}
              onChange={(e) => change({ theme: e.target.value as Appearance['theme'] })}
            >
              {THEMES.map(({ value, label }) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </label>
          <fieldset className="appearance-accents">
            <legend>Accent color</legend>
            <div className="appearance-accent-options">
              {ACCENTS.map(({ value, label }) => (
                <label className="appearance-accent-choice" key={value}>
                  <input
                    type="radio"
                    name="accent"
                    value={value}
                    checked={accent === value}
                    onChange={() => change({ accent: value })}
                  />
                  <span className="appearance-swatch" data-accent={value} aria-hidden="true" />
                  {label}
                </label>
              ))}
            </div>
          </fieldset>
          <label className="workspace-setting">
            Font
            <select
              value={font}
              onChange={(e) => change({ font: e.target.value as Appearance['font'] })}
            >
              {FONTS.map(({ value, label }) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </label>
          {!kept && (
            <p role="status">These changes last until you close Mitzo: this device’s storage is unavailable.</p>
          )}
          <div className="appearance-preview" aria-label="Appearance preview" role="group">
            <p className="workspace-eyebrow">Your Mitzo</p>
            <h3>A little more room for what matters.</h3>
            <p>Your conversations, ideas and next steps, in one clear place.</p>
            <span className="appearance-preview-action">Ready when you are</span>
          </div>
          <button type="button" className="appearance-reset" onClick={reset}>
            Reset appearance
          </button>
        </div>
      </section>
    </Page>
  );
}
