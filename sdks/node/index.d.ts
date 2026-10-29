import { EventEmitter } from "events";

export const PROTOCOL_VERSION: number;
export const ERR_COMMAND: number;
export const ERR_NOT_READY: number;
export const ERR_CANCELLED: number;
export const ERR_NO_SUCH_TAB: number;

export interface Pane {
  /** The pane's id (its browser's): unique across windows, stable for the pane's life. */
  id: number;
  /** The id of the tab holding it. */
  tab: number;
  url: string;
  title: string;
  loading: boolean;
  /** The tab's focused pane: what page methods act on by default. */
  focused: boolean;
  name: string | null;
}

export interface Tab {
  index: number;
  /** The tab's own id (from 0.29; up to 0.28 it was the focused pane's id). */
  id: number;
  window: number;
  /** The focused pane's URL, title and loading state. */
  url: string;
  title: string;
  loading: boolean;
  pinned: boolean;
  current: boolean;
  private: boolean;
  name: string | null;
  layout: "tile" | "monocle";
  pane_count: number;
  panes: Pane[];
}

/** `pane.opened`, `pane.closed` and `pane.focused` event data. */
export interface PaneEvent {
  tab: number;
  pane: number;
}

export interface Bookmark {
  url: string;
  title: string;
  /** A path like `Work/Jira`; `""` is the top level. */
  folder: string;
  /** RFC 3339, or `""` when unknown. */
  added: string;
}

export interface Message {
  level: "info" | "warning" | "error";
  text: string;
}

export interface Invocation {
  name: string;
  args: string[];
  flags: Record<string, true | string>;
  count: number | null;
  tab: Tab;
  rawArgs: string[];
  flag(name: string, def?: any): any;
}

export interface ArgSpec {
  name: string;
  kind?: "positional" | "optional" | "vararg" | "flag" | "option";
  short?: string;
  desc?: string;
  choices?: string[];
}

export interface CommandSpec {
  desc?: string;
  args?: Array<string | ArgSpec>;
  count?: boolean;
  modes?: string[];
  maxsplit?: number;
}

export type TabRef = { id: number } | { index: number } | {};
/** Where a page method runs: a pane, or the focused pane of a tab. */
export type PageRef = TabRef | { pane: number };
/** The tab of a `pane.*` method: a tab id, or `{ index }`. */
export type PaneTabRef = number | { tab: number } | { index: number };
export type CommandResult = void | string | Array<string | Message>;

export class RpcError extends Error {
  code: number;
  data: any;
  readonly messages: Message[];
}

export class Ermine extends EventEmitter {
  static connect(socket?: string): Promise<Ermine>;
  readonly closed: boolean;
  call(method: string, params?: object): Promise<any>;
  close(): void;
  wait(): Promise<void>;
  version(): Promise<{ ermine: string; chromium: string; cef: string; protocol: number; socket: string }>;
  run(command: string, count?: number): Promise<Message[]>;
  tabs(): Promise<Tab[]>;
  current(): Promise<Tab>;
  open(
    url: string,
    opts?: {
      background?: boolean;
      related?: boolean;
      window?: boolean;
      private?: boolean;
      /** @deprecated use `private` */
      priv?: boolean;
    },
  ): Promise<Tab | null>;
  closeTab(tab?: TabRef, force?: boolean): Promise<boolean>;
  focus(tab: TabRef): Promise<Tab>;
  eval(code: string, tab?: PageRef): Promise<any>;
  text(tab?: PageRef): Promise<string>;
  html(tab?: PageRef): Promise<string>;
  selection(tab?: PageRef): Promise<string>;
  panes(tab?: PaneTabRef): Promise<Pane[]>;
  paneOpen(opts?: { url?: string; tab?: PaneTabRef; position?: "stack" | "master" }): Promise<Pane>;
  paneClose(pane: number, force?: boolean): Promise<boolean>;
  paneFocus(pane: number): Promise<Pane>;
  paneMove(pane: number, tab: number | "new"): Promise<Tab>;
  paneLayout(layout: "tile" | "monocle" | "toggle", tab?: PaneTabRef): Promise<Tab>;
  get(name: string, url?: string): Promise<any>;
  set(name: string, value: any, opts?: { temp?: boolean; pattern?: string }): Promise<any>;
  unset(name: string, opts?: { temp?: boolean; pattern?: string }): Promise<any>;
  message(text: string, level?: "info" | "warning" | "error"): Promise<null>;
  ask(kind: "yesno" | "text" | "alert", title: string, def?: any): Promise<any>;
  choose(title: string, items: string[], def?: number): Promise<number>;
  pick(title: string, items: Array<string | { text: string; desc?: string; extra?: string }>, def?: string): Promise<{ answer: string; index: number | null }>;
  windows(): Promise<Array<{ id: number; active: boolean; private: boolean; tabs: number; current: number }>>;
  bookmarks(folder?: string): Promise<Bookmark[]>;
  bookmarkAdd(opts?: { url?: string; title?: string; folder?: string; toggle?: boolean }): Promise<Bookmark | null>;
  quit(): Promise<null>;
  command(name: string, spec: CommandSpec, handler: (inv: Invocation) => CommandResult | Promise<CommandResult>): Promise<void>;
  command(name: string, handler: (inv: Invocation) => CommandResult | Promise<CommandResult>): Promise<void>;
  unregister(name: string): Promise<void>;
  bind(key: string, command: string, mode?: string): Promise<any>;
  unbind(key: string, mode?: string): Promise<any>;
  on(event: string, listener: (data: any, ...rest: any[]) => void): this;
}

export function connect(socket?: string): Promise<Ermine>;
export function socketPath(dir?: string): string;
export function fnv1a64(buf: Uint8Array): bigint;
