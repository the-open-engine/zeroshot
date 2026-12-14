/** Independent of the snapshot schema. A legacy frame still understands full v1 snapshots. */
export const HOST_PROTOCOL = { version: 1, patches: true, actions: false } as const;

export function negotiate(value?: Partial<typeof HOST_PROTOCOL>) {
  const compatible = value?.version === HOST_PROTOCOL.version;
  return { patches: compatible && value?.patches === true };
}
