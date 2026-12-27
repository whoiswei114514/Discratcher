export interface Box { left: number; top: number; right: number; bottom: number }

/** The roomiest place for the card that leaves every target clear, near the first of them. */
export function findTutorialSpace(targets: readonly Box[], width: number, height: number, preferredHeight = 520): Box {
  const viewport = { left: 8, top: 8, right: Math.max(8, width - 8), bottom: Math.max(8, height - 8) }
  const obstacles = targets.map((rect) => ({
    left: Math.max(viewport.left, rect.left - 32), top: Math.max(viewport.top, rect.top - 32),
    right: Math.min(viewport.right, rect.right + 32), bottom: Math.min(viewport.bottom, rect.bottom + 32),
  })).filter((rect) => rect.right > rect.left && rect.bottom > rect.top)
  const edges = [...new Set([viewport.left, viewport.right, ...obstacles.flatMap((rect) => [rect.left, rect.right])])].sort((a, b) => a - b)
  let best = viewport
  let bestScore = -1
  for (let left = 0; left < edges.length - 1; left++) {
    for (let right = left + 1; right < edges.length; right++) {
      const x1 = edges[left], x2 = edges[right]
      const blocked = obstacles.filter((rect) => rect.left < x2 && rect.right > x1).sort((a, b) => a.top - b.top)
      let top = viewport.top
      for (const rect of [...blocked, { ...viewport, top: viewport.bottom }]) {
        const availableHeight = rect.top - top
        const availableWidth = x2 - x1
        // A comfortable reading width first; short of height, the card scrolls.
        const score = Math.min(340, availableWidth) * Math.min(520, availableHeight)
          * (availableWidth >= Math.min(280, width - 16) ? 2 : 1)
        if (availableHeight > 0 && score > bestScore) {
          best = { left: x1, right: x2, top, bottom: rect.top }
          bestScore = score
        }
        top = Math.max(top, rect.bottom)
      }
    }
  }
  // A target taking all but the whole window leaves no room beside it: the card lies over its lower end.
  const target = targets[0] ?? viewport
  if (best.right - best.left < Math.min(280, width - 16)) best = { ...viewport, top: Math.max(viewport.top, Math.min(viewport.bottom, target.bottom) - preferredHeight - 24) }
  // Whole pixels throughout: text on a card that sits between them is drawn soft.
  const cardWidth = Math.floor(Math.min(340, best.right - best.left))
  const cardHeight = Math.floor(Math.min(preferredHeight, best.bottom - best.top))
  const left = Math.round(Math.max(best.left, Math.min(best.right - cardWidth, (target.left + target.right - cardWidth) / 2)))
  const top = Math.round(Math.max(best.top, Math.min(best.bottom - cardHeight, (target.top + target.bottom - cardHeight) / 2)))
  return { left, top, right: left + cardWidth, bottom: top + cardHeight }
}

/** A curve from the card's edge to the target's, crossing neither; none for a card lying on its target. */
export function tutorialConnector(card: Box, target: Box): string {
  if (card.left < target.right && card.right > target.left && card.top < target.bottom && card.bottom > target.top) return ''
  const cx = (card.left + card.right) / 2, cy = (card.top + card.bottom) / 2
  const tx = (target.left + target.right) / 2, ty = (target.top + target.bottom) / 2
  if (target.left >= card.right || target.right <= card.left) {
    const x1 = tx > cx ? card.right : card.left
    const x2 = tx > cx ? target.left - 4 : target.right + 4
    const middle = (x1 + x2) / 2
    return `M ${x1} ${cy} C ${middle} ${cy}, ${middle} ${ty}, ${x2} ${ty}`
  }
  const y1 = ty > cy ? card.bottom : card.top
  const y2 = ty > cy ? target.top - 4 : target.bottom + 4
  const middle = (y1 + y2) / 2
  return `M ${cx} ${y1} C ${cx} ${middle}, ${tx} ${middle}, ${tx} ${y2}`
}
