/**
 * Ring buffer utility for zustand stores.
 *
 * Returns a NEW array reference (required for zustand immutability / re-render).
 * Items are maintained in insertion order (FIFO).
 *
 * When the buffer is full, the oldest item is replaced.
 * The returned array is always <= maxSize elements.
 */
/**
 * Push an item into the ring buffer, returning a new array.
 *
 * Time complexity: O(n) per push when at capacity due to `slice(1)` + spread copy.
 * This is acceptable at the expected max size of n=1000.
 */
export function pushToRing<T>(items: T[], newItem: T, maxSize: number): T[] {
  if (maxSize <= 0) return [];
  if (items.length < maxSize) {
    return [...items, newItem];
  }
  // Buffer is full: drop the oldest (index 0) and append the new item.
  // slice(1) produces a new array (single allocation, O(n) copy but avoids shift mutation).
  return [...items.slice(1), newItem];
}
