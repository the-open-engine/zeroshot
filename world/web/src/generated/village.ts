// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.

export type Lot = {
  at: [number, number];
  door: [number, number];
  importers?: (number | null);
  loc: number;
  path: string;
  states: Array<[number, number]>;
};

export type VillagePage = {
  grouping: string;
  loading?: (boolean | null);
  locations?: (Record<string, Array<number>> | null);
  root?: (Ward | null);
  tiles: Record<string, VillageTile>;
  version?: (string | null);
};

export type VillageTile = {
  lots: Array<Lot>;
  streets: Array<[[number, number], [number, number]]>;
  wards: Array<Ward>;
};

export type Ward = {
  alive: number;
  at: [number, number];
  cluster?: boolean;
  count: number;
  file?: (string | null);
  hull: Array<[number, number]>;
  id: number;
  landmarks: Array<Lot>;
  loc: number;
  path: string;
  r: number;
  spans: Array<[number, number]>;
};

export type VillageResponse = (VillagePage | {
  unavailable: string;
});
