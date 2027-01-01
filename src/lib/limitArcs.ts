// Radius 15, centre (20, 20). Inset each end by 14° so the gap between
// the round caps is 2 * 15 * sin(14°) - 3.5 ≈ 3.76 on both sides.
// Both paths start on the left. Only the lower one sweeps anticlockwise.
export const TOP_ARC = 'M 5.45 16.37 A 15 15 0 0 1 34.55 16.37'
export const BOTTOM_ARC = 'M 5.45 23.63 A 15 15 0 0 0 34.55 23.63'
