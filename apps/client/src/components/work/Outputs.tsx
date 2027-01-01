// An item's saved documents, from today's components/WorkOutputs.tsx. A document
// opens in place and is read by range (docs/app.md 3.6); Markdown is drawn as
// text, as today's SavedArtifactDialog draws it. The service takes no
// upload, sends no whole file to download or share, and keeps back the chat and
// the path a document came from.

import { useWorkState } from '../../data/work/context';
import { ARTIFACTS_LIMIT, type ArtifactMeta } from '../../data/work/types';
import { Icon } from '../chat/Icon';
import { Markdown } from '../chat/Markdown';
import { RefusalLine, bytes } from './parts';

function Reader({ id }: { id: string }) {
  const reader = useWorkState((s) => s.readers[id]);
  const readMore = useWorkState((s) => s.readMore);
  const closeArtifact = useWorkState((s) => s.closeArtifact);
  if (!reader) return null;
  const { meta } = reader;
  return (
    <div className="work-reader" aria-label={`Reading ${meta.title}`}>
      <p className="work-quiet">
        Read {bytes(reader.read)} of {bytes(meta.size)} · revision {meta.revision}
      </p>
      {reader.binary ? (
        <p>This document is not text, so it is not shown here.</p>
      ) : /\.mdx?$/i.test(meta.filename) ? (
        <div className="work-document">
          <Markdown text={reader.text} />
        </div>
      ) : (
        <pre className="work-artifact-text">{reader.text}</pre>
      )}
      {reader.state === 'loading' && (
        <p className="work-quiet" role="status">
          Reading…
        </p>
      )}
      {reader.state === 'failed' && reader.refusal && (
        <RefusalLine refusal={reader.refusal}>
          {reader.refusal.code !== 'artifact_not_found' && (
            <button type="button" className="work-secondary" onClick={() => void readMore(id)}>
              Try again
            </button>
          )}
        </RefusalLine>
      )}
      {reader.state === 'ready' && reader.nextOffset !== null && !reader.binary && (
        <button type="button" className="work-secondary" onClick={() => void readMore(id)}>
          Read more
        </button>
      )}
      <button type="button" className="work-secondary" onClick={() => closeArtifact(id)}>
        Close
      </button>
    </div>
  );
}

function Output({ meta }: { meta: ArtifactMeta }) {
  const reader = useWorkState((s) => s.readers[meta.id]);
  const openArtifact = useWorkState((s) => s.openArtifact);
  return (
    <li>
      <span className="output-file-icon">
        <Icon name="file" size={16} />
      </span>
      <div className="output-row-copy">
        <button
          type="button"
          className="output-open"
          onClick={() => {
            if (reader?.meta.revision !== meta.revision) void openArtifact(meta);
          }}
        >
          <strong>{meta.title}</strong>
        </button>
        <span className="output-meta">{meta.filename}</span>
        <span className="output-meta">
          Revision {meta.revision} · {meta.size.toLocaleString()} bytes
        </span>
        <details className="output-provenance">
          <summary>Provenance</summary>
          <dl>
            <dt>SHA-256</dt>
            <dd>{meta.sha256}</dd>
            <dt>Saved revision date</dt>
            <dd>{meta.createdAt}</dd>
          </dl>
        </details>
      </div>
      {reader && <Reader id={meta.id} />}
    </li>
  );
}

export function Outputs({ itemId }: { itemId: string }) {
  const artifacts = useWorkState((s) => s.artifacts[itemId]);
  const readers = useWorkState((s) => s.readers);
  const revalidate = useWorkState((s) => s.revalidate);
  const list = artifacts?.list ?? [];
  const failed = artifacts?.state === 'failed';
  const loading = !failed && artifacts?.state !== 'ready' && list.length === 0;
  // A document being read that is no longer listed keeps its reader, with what happened.
  const unlisted = Object.values(readers).filter(
    (r) => r.meta.itemId === itemId && !list.some((m) => m.id === r.meta.id),
  );
  return (
    <section className="work-outputs" aria-label="Outputs">
      <div className="output-section-heading">
        <h2>Outputs</h2>
        <p>
          {loading
            ? 'Loading saved files…'
            : failed
              ? 'Saved files unavailable'
              : `${list.length} saved file${list.length === 1 ? '' : 's'}`}
        </p>
      </div>
      {loading && <p role="status">Loading saved outputs…</p>}
      {failed && artifacts.refusal && (
        <RefusalLine refusal={artifacts.refusal}>
          <button
            type="button"
            className="work-secondary"
            onClick={() => void revalidate({ kind: 'item', itemId })}
          >
            Retry
          </button>
        </RefusalLine>
      )}
      {!loading && !failed && list.length === 0 && <p>No saved outputs yet.</p>}
      {list.length > 0 && (
        <ul className="output-list">
          {list.map((meta) => (
            <Output key={meta.id} meta={meta} />
          ))}
        </ul>
      )}
      {list.length >= ARTIFACTS_LIMIT && <p>Showing the latest {ARTIFACTS_LIMIT} saved outputs.</p>}
      {unlisted.map(({ meta }) => (
        <div key={meta.id}>
          <p className="work-quiet">{meta.title}</p>
          <Reader id={meta.id} />
        </div>
      ))}
    </section>
  );
}
