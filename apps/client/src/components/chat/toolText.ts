// What a tool call says about itself: its one-line summary and its input as
// today's app shows them (packages/protocol/src/tool-summary.ts), and its
// result as text. The kernel passes arguments through as the harness gave
// them, so every field is read as unknown.

import { languageFromPath } from './highlight';

const SUMMARY_CHARS = 200;

/** Content or arguments as text: a string as it is, anything else as JSON. */
export function asText(v: unknown): string {
  if (typeof v === 'string') return v;
  try {
    return JSON.stringify(v, null, 2) ?? String(v);
  } catch {
    // Not JSON (a cycle cannot arrive over the wire): still shown, never blank.
    return String(v);
  }
}

type Fields = Record<string, unknown>;

const fieldsOf = (v: unknown): Fields | undefined =>
  typeof v === 'object' && v !== null && !Array.isArray(v) ? (v as Fields) : undefined;

const str = (v: unknown): string => (typeof v === 'string' ? v : '');

/** One line for the pill's header. A shape it does not know is shown as its JSON. */
export function summarizeToolInput(tool: string, args: unknown): string {
  const f = fieldsOf(args);
  const known = f && summaryOf(tool, f);
  if (known) return known.slice(0, SUMMARY_CHARS);
  if (args === undefined) return '';
  const text = typeof args === 'string' ? args : (JSON.stringify(args) ?? '');
  return text.slice(0, SUMMARY_CHARS);
}

function summaryOf(tool: string, f: Fields): string {
  switch (tool) {
    case 'Read':
    case 'Edit':
    case 'StrReplace':
      return str(f.file_path);
    case 'Write':
      return str(f.file_path) && `${str(f.file_path)} (${str(f.content).length} chars)`;
    case 'Bash':
      return str(f.command);
    case 'Glob':
      return str(f.pattern) && `${str(f.pattern)} in ${str(f.path) || 'workspace'}`;
    case 'Grep':
      return str(f.pattern) && `/${str(f.pattern)}/ in ${str(f.path) || 'workspace'}`;
    case 'WebSearch':
      return str(f.search_term) || str(f.query);
    case 'WebFetch':
      return str(f.url);
    case 'Agent':
      return [str(f.subagent_type), str(f.description)].filter(Boolean).join(' · ');
    default:
      return '';
  }
}

/** A tool's input in the form its pill opens to. */
type KnownInput =
  | { type: 'read'; path: string; language?: string }
  | { type: 'write'; path: string; contents: string; language?: string }
  | { type: 'diff'; path: string; before: string; after: string; language?: string }
  | { type: 'command'; command: string; language: 'bash' }
  | { type: 'agent'; prompt: string; language?: undefined };

/** `rest` is every argument the form does not show, so nothing is hidden. */
export type InputDetail = KnownInput & { rest?: Fields };

/** The arguments each tool's form shows: all text, and all there, or it is not that form. */
const FORMS: Record<string, { fields: string[]; form: (...f: string[]) => KnownInput }> = {
  Read: {
    fields: ['file_path'],
    form: (path) => ({ type: 'read', path, language: languageFromPath(path) }),
  },
  Write: {
    fields: ['file_path', 'content'],
    form: (path, contents) => ({ type: 'write', path, contents, language: languageFromPath(path) }),
  },
  Edit: {
    fields: ['file_path', 'old_string', 'new_string'],
    form: (path, before, after) => ({
      type: 'diff',
      path,
      before,
      after,
      language: languageFromPath(path),
    }),
  },
  Bash: {
    fields: ['command'],
    form: (command) => ({ type: 'command', command, language: 'bash' }),
  },
  Agent: { fields: ['prompt'], form: (prompt) => ({ type: 'agent', prompt }) },
};
const SAME_FORM: Record<string, string> = { StrReplace: 'Edit', Shell: 'Bash' };

/**
 * The known tools' input, or undefined when the input is not in the shape its
 * tool has: then the pill shows the input itself.
 */
export function inputDetail(tool: string, args: unknown): InputDetail | undefined {
  const f = fieldsOf(args);
  const name = SAME_FORM[tool] ?? tool;
  if (!f || !Object.hasOwn(FORMS, name)) return undefined;
  const { fields, form } = FORMS[name];
  const values = fields.map((key) => f[key]);
  if (!values.every((v) => typeof v === 'string') || !values[0]) return undefined;
  const rest = Object.entries(f).filter(([key]) => !fields.includes(key));
  return { ...form(...values), ...(rest.length > 0 && { rest: Object.fromEntries(rest) }) };
}

/** A result as text: its text blocks joined, or anything else as JSON. */
export function resultText(result: unknown): string {
  if (Array.isArray(result) && result.length > 0) {
    const texts = result.map((block) => {
      const f = fieldsOf(block);
      return f?.type === 'text' && typeof f.text === 'string' ? f.text : undefined;
    });
    if (texts.every((t) => t !== undefined)) return texts.join('\n');
  }
  return asText(result);
}
