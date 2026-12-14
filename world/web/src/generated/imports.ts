// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.

export type ImportEdge = {
  kind: ImportKind;
  source: string;
  target: string;
};

export type ImportGraph = {
  commit: string;
  coverage: Record<string, unknown>;
  edges: Array<ImportEdge>;
  files: Array<string>;
};

export type ImportKind = "runtime" | "typeOnly" | "structural";

export type ImportResponse = (ImportGraph | {
  unavailable: string;
} | {
  loading: boolean;
});
