import { createStore, createPrefStore } from '../src/store';
import type { WorldCapabilities } from '../src/types';

export function testState(capabilities: WorldCapabilities = { localActions: false, recording: true }) {
  return createStore(createPrefStore(null), capabilities);
}
