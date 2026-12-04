import { useEffect, type RefObject } from 'react';

const NAME = 'run-search';
/** The transcript marks its own text; headings and counts are not what was searched. */
const SKIPPED = '.history-transcript, summary, mark';

/** Every place `needle` (lower case) occurs in the text under `root`, as ranges over that text. */
export function matchRanges(root: ParentNode, needle: string): Range[] {
  const ranges: Range[] = [];
  if (!needle) return ranges;
  const walker = root.ownerDocument!.createTreeWalker(root as Node, NodeFilter.SHOW_TEXT, {
    acceptNode: (node) =>
      node.parentElement?.closest(SKIPPED) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT,
  });
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const text = node.nodeValue!.toLowerCase();
    for (let at = text.indexOf(needle); at !== -1; at = text.indexOf(needle, at + needle.length)) {
      const range = root.ownerDocument!.createRange();
      range.setStart(node, at);
      range.setEnd(node, at + needle.length);
      ranges.push(range);
    }
  }
  return ranges;
}

/**
 * Marks a search's matches in the records under `root` without re-rendering them, so a formatted
 * result keeps its lists and headings while its matches light up. Browsers without text highlights
 * still show the match counts.
 */
export function useSearchMarks(root: RefObject<HTMLElement | null>, query: string) {
  useEffect(() => {
    const element = root.current;
    const registry = typeof CSS === 'undefined' ? undefined : CSS.highlights;
    const needle = query.trim().toLowerCase();
    if (!element || !registry || typeof Highlight === 'undefined' || !needle) return;
    let frame = 0;
    const mark = () => {
      frame = 0;
      const ranges = [...element.querySelectorAll('.step-section-body')].flatMap((body) =>
        matchRanges(body, needle)
      );
      if (ranges.length) registry.set(NAME, new Highlight(...ranges));
      else registry.delete(NAME);
    };
    // Records open, page and grow after the search was typed.
    const watcher = new MutationObserver(() => {
      frame ||= requestAnimationFrame(mark);
    });
    watcher.observe(element, { childList: true, subtree: true, characterData: true });
    mark();
    return () => {
      watcher.disconnect();
      if (frame) cancelAnimationFrame(frame);
      registry.delete(NAME);
    };
  }, [root, query]);
}
