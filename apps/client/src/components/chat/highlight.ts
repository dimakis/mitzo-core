// Syntax highlighting for code blocks, with today's languages
// (components/CodeBlock.tsx) and today's map from a file's name to its
// language (packages/protocol/src/language.ts). The result is React elements,
// never an HTML string, so nothing in a tool's output is read as markup.

import { toJsxRuntime } from 'hast-util-to-jsx-runtime';
import clojure from 'highlight.js/lib/languages/clojure';
import cmake from 'highlight.js/lib/languages/cmake';
import dart from 'highlight.js/lib/languages/dart';
import dockerfile from 'highlight.js/lib/languages/dockerfile';
import elixir from 'highlight.js/lib/languages/elixir';
import erlang from 'highlight.js/lib/languages/erlang';
import haskell from 'highlight.js/lib/languages/haskell';
import latex from 'highlight.js/lib/languages/latex';
import nginx from 'highlight.js/lib/languages/nginx';
import nix from 'highlight.js/lib/languages/nix';
import ocaml from 'highlight.js/lib/languages/ocaml';
import powershell from 'highlight.js/lib/languages/powershell';
import protobuf from 'highlight.js/lib/languages/protobuf';
import scala from 'highlight.js/lib/languages/scala';
import { common, createLowlight } from 'lowlight';
import type { ReactNode } from 'react';
import { Fragment, jsx, jsxs } from 'react/jsx-runtime';

/** `common` holds the rest of today's list; markdown's code blocks use the same set. */
export const languages = {
  ...common,
  clojure,
  cmake,
  dart,
  dockerfile,
  elixir,
  erlang,
  haskell,
  latex,
  nginx,
  nix,
  ocaml,
  powershell,
  protobuf,
  scala,
};

const lowlight = createLowlight(languages);

/** Longer code is shown plain: today's app never colours more than this either. */
const MAX_HIGHLIGHTED = 50_000;

/** The code with its syntax coloured, or as it is when its language is not known. */
export function highlight(code: string, language: string | undefined): ReactNode {
  if (!language || code.length > MAX_HIGHLIGHTED || !lowlight.registered(language)) return code;
  return toJsxRuntime(lowlight.highlight(language, code), { Fragment, jsx, jsxs });
}

const EXTENSIONS: Record<string, string> = {
  js: 'javascript',
  jsx: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  ts: 'typescript',
  tsx: 'typescript',
  mts: 'typescript',
  cts: 'typescript',
  py: 'python',
  pyi: 'python',
  pyw: 'python',
  sh: 'bash',
  bash: 'bash',
  zsh: 'bash',
  fish: 'bash',
  html: 'xml',
  htm: 'xml',
  xml: 'xml',
  svg: 'xml',
  css: 'css',
  scss: 'scss',
  less: 'less',
  json: 'json',
  yaml: 'yaml',
  yml: 'yaml',
  toml: 'ini',
  ini: 'ini',
  env: 'ini',
  rs: 'rust',
  go: 'go',
  c: 'c',
  h: 'c',
  cpp: 'cpp',
  cc: 'cpp',
  cxx: 'cpp',
  hpp: 'cpp',
  java: 'java',
  kt: 'kotlin',
  kts: 'kotlin',
  swift: 'swift',
  cs: 'csharp',
  mm: 'objectivec',
  dart: 'dart',
  scala: 'scala',
  sbt: 'scala',
  hs: 'haskell',
  lhs: 'haskell',
  ml: 'ocaml',
  mli: 'ocaml',
  clj: 'clojure',
  cljs: 'clojure',
  cljc: 'clojure',
  edn: 'clojure',
  ex: 'elixir',
  exs: 'elixir',
  erl: 'erlang',
  hrl: 'erlang',
  rb: 'ruby',
  lua: 'lua',
  pl: 'perl',
  php: 'php',
  r: 'r',
  ps1: 'powershell',
  psm1: 'powershell',
  psd1: 'powershell',
  md: 'markdown',
  mdx: 'markdown',
  tex: 'latex',
  dockerfile: 'dockerfile',
  conf: 'nginx',
  nix: 'nix',
  wat: 'wasm',
  wast: 'wasm',
  sql: 'sql',
  diff: 'diff',
  patch: 'diff',
  graphql: 'graphql',
  gql: 'graphql',
  proto: 'protobuf',
  makefile: 'makefile',
  cmake: 'cmake',
};

/** A file's language from its whole name (Dockerfile, Makefile), then its extension. */
export function languageFromPath(path: string): string | undefined {
  const name = (path.split('/').pop() ?? '').toLowerCase();
  if (Object.hasOwn(EXTENSIONS, name)) return EXTENSIONS[name];
  const dot = name.lastIndexOf('.');
  const extension = name.slice(dot + 1);
  return dot >= 0 && Object.hasOwn(EXTENSIONS, extension) ? EXTENSIONS[extension] : undefined;
}
