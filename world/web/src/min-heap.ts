/** Binary min-heap for the occasional obstructed street. */
export function push<T extends { rank: number }>(heap: T[], step: T) {
  let i = heap.length;
  while (i > 0) {
    const parent = (i - 1) >>> 1;
    if (heap[parent].rank <= step.rank) break;
    heap[i] = heap[parent];
    i = parent;
  }
  heap[i] = step;
}

export function pop<T extends { rank: number }>(heap: T[]) {
  const first = heap[0], last = heap.pop()!;
  if (!heap.length) return first;
  let i = 0;
  while (2 * i + 1 < heap.length) {
    let child = 2 * i + 1;
    if (child + 1 < heap.length && heap[child + 1].rank < heap[child].rank) child++;
    if (last.rank <= heap[child].rank) break;
    heap[i] = heap[child];
    i = child;
  }
  heap[i] = last;
  return first;
}
