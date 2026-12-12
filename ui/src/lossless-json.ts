/** Preserve integer JSON values which cannot be represented by a JavaScript number. */
export class ExactInteger {
  constructor(readonly source: string) {}
  toString() {
    return this.source;
  }
  toJSON(): unknown {
    const raw = (JSON as unknown as { rawJSON?: (source: string) => unknown }).rawJSON;
    if (!raw) throw new Error('This browser cannot display this answer without losing precision.');
    return raw(this.source);
  }
}

export function parseLosslessJson(text: string): unknown {
  return JSON.parse(text, (_key, value: unknown, context?: { source?: string }) => {
    if (typeof value !== 'number' || !Number.isInteger(value) || Number.isSafeInteger(value))
      return value;
    if (!context?.source) throw new Error('Lossless JSON decoding is unavailable.');
    if (/^-?\d+$/.test(context.source)) return new ExactInteger(context.source);
    return value;
  });
}
