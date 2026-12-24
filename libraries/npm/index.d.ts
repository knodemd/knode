/** Who makes a change. An agent has a stable, lower-case name, such as `my-bot`. */
export interface Author {
  name: string;
  /** An agent, not a person. */
  agent?: boolean;
  /** The session of the agent. */
  session?: string;
  /** Where the content comes from: a file, a URL, a project folder. */
  source?: string;
}

export interface NewNode {
  /** Not empty, without `[`, `]` or `|`. */
  title: string;
  /** Markdown. Its `[[links]]` become links. */
  body?: string;
  /** `note` when absent. */
  kind?: string;
  tags?: string[];
  properties?: Record<string, string>;
}

/** What to change in a node. What is absent stays. */
export interface NodeChanges {
  title?: string;
  body?: string;
  kind?: string;
  /** All the tags it has from now on. */
  tags?: string[];
}

export interface Node {
  /** A ULID. */
  id: string;
  kind: string;
  title: string;
  body: string;
  tags: string[];
  properties: Record<string, string>;
  /** Milliseconds since 1970, like every time here. */
  createdAt: number;
  updatedAt: number;
  createdBy: string;
  updatedBy: string;
}

export interface NodeSummary {
  id: string;
  kind: string;
  title: string;
  updatedAt: number;
  /** In a search, the text around the match, with the words found between `**`. */
  snippet: string;
}

export interface Link {
  /** Such as `mentions` or `part-of`. */
  kind: string;
  /** How it reads from the node: `part of`, or `has part` from the other side. */
  label: string;
  outgoing: boolean;
  /** The node at the other end. */
  id: string;
  title: string;
}

export interface Version {
  /** To restore it. */
  number: number;
  operation: "create" | "update" | "delete";
  changedAt: number;
  changedBy: string;
  title: string;
  body: string;
}

export interface WikiLink {
  destination: string;
  label: string | null;
  /** Written `![[...]]`. */
  embed: boolean;
}

export type ErrorCode = "not-a-space" | "unsupported" | "not-found" | "invalid" | "storage" | "busy";

export class KnodeError extends Error {
  code: ErrorCode;
}

/** The plain text of a Markdown text, as searches read it. */
export function plainText(markdown: string): string;

/** The `[[links]]` of a Markdown text, in order. */
export function wikiLinks(markdown: string): WikiLink[];

/** An open `.knode` space. Only one program should have a space open at a time. */
export class Space {
  private constructor();
  /** Creates an empty space at `path`, which must end in `.knode` and not exist. */
  static create(path: string, name: string): Space;
  /** Opens a space. One of an earlier version of the format is brought up to date. */
  static open(path: string): Space;
  close(): void;
  info(): { id: string; name: string; count: number };
  node(id: string): Node | null;
  /** The nodes that changed last, newest first. */
  recent(limit?: number): NodeSummary[];
  /** The nodes with every word, best first. The last word may be unfinished. */
  search(query: string, limit?: number): NodeSummary[];
  /** The links from a node and to it. */
  links(id: string): Link[];
  /** Every version of a node, newest first, also after it is deleted. */
  history(id: string): Version[];
  createNode(node: NewNode, by: Author): Node;
  updateNode(id: string, changes: NodeChanges, by: Author): Node;
  /** The other properties stay. */
  setProperties(id: string, properties: Record<string, string>, by: Author): void;
  /** Its versions stay, so it can be restored. */
  deleteNode(id: string, by: Author): void;
  /** Puts a node back to the `number` of one of its versions. */
  restore(id: string, version: number, by: Author): Node;
  link(from: string, kind: string, to: string, by: Author): void;
  /** Whether there was one. */
  unlink(from: string, kind: string, to: string, by: Author): boolean;
}
