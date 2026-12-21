/** Pure ground shapes kept on the world: each town's forest clearing and the continental coast. */

export interface SettlementClearing {
  town?: string;
  cx: number;
  cy: number;
  maturity: number;
  pts: [number, number][];
  radii: number[];
  maxR: number;
}

export interface CoastLobe {
  /** Stable source identities for layout audits, independent of lobe ordering. */
  sources?: string[];
  x: number;
  y: number;
  r: number;
}

export interface WorldCoast {
  key: string;
  lobes: CoastLobe[];
  roadSegs: number[][];
  minX: number;
  maxX: number;
  minY: number;
  maxY: number;
}
