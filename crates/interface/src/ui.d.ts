// Ambient declarations for authored ui/game.jsx. Types are for editors only.
// The build applies the same lowering exposed by ui.transform.
type Key = string | number
type Point = [number, number]
type Position3 = [number, number, number]
interface Viewport {
  size: Point
  safeArea: [number, number, number, number]
  scale: number
  pixelRatio: number
  textScale: number
  locale: string
  theme: string
  reducedMotion: boolean
  contrast: boolean
  variables: Record<string, string>
}
interface InterfaceView<State = Record<string, unknown>, Gameplay = Record<string, unknown>> {
  game: Readonly<{ tick: number, phase: string, title: string, state: Gameplay,
    hud: Record<string, unknown>, outcome?: unknown, [field: string]: unknown }>
  state: State
  viewport: Viewport
  focus: string
  hover: string
  drag: string
  pointer: Point
  scroll: Record<string, number>
  strings: Record<string, string>
  rtl: boolean
  reducedMotion: boolean
}
interface WorldSurface {
  origin: Position3
  right: Position3
  down: Position3
  twoSided?: boolean
  ignore?: string
  mask?: number
}
interface TextSelection {
  /** Directed extended grapheme offsets in the committed input value. */
  anchor: number
  caret: number
}
interface InterfaceEvent {
  id: string
  current: string
  serial: number
  phase: "target" | "bubble"
  action?: string
  kind: string
  source: string
  value?: unknown
  detail: { point?: Point, key?: string, text?: string, from?: string, to?: string,
    selection?: TextSelection, anchor?: number, caret?: number,
    checked?: boolean, value?: number | boolean, previous?: number | boolean | string,
    fraction?: number, delta?: number, offset?: number, hit?: string, device?: string,
    world?: Position3, ray?: { origin: Position3, direction: Position3 },
    surface?: { id: string, uv: Point, local: Point, point: Position3 }, [field: string]: unknown }
}
interface ElementProps {
  id?: string
  key?: Key
  role?: string
  class?: string
  className?: string
  style?: string | Record<string, string | number>
  children?: unknown
  label?: string
  stringKey?: string
  disabled?: boolean
  focusable?: boolean
  autofocus?: boolean
  tabIndex?: number
  selected?: boolean
  checked?: boolean
  value?: string | number | boolean
  min?: number
  max?: number
  step?: number
  orientation?: "horizontal" | "vertical"
  modal?: boolean
  stopPropagation?: boolean
  draggable?: boolean
  dropTarget?: boolean
  src?: string
  slice?: number
  world?: Position3
  meters?: number
  surface?: WorldSurface
  depth?: "always" | "scene"
  onPress?: string
  onPointerDown?: string
  onPointerUp?: string
  onFocus?: string
  onBlur?: string
  onKey?: string
  onScroll?: string
  onWheel?: string
  onInput?: string
  onSelect?: string
  onChange?: string
  onSubmit?: string
  onComposition?: string
  onDrop?: string
  onDrag?: string
  onCancel?: string
  onHover?: string
  [name: string]: unknown
}
declare namespace JSX {
  interface Element { tag: string, props: ElementProps, children: Element[], text: string, source: string }
  interface IntrinsicAttributes { key?: Key }
  interface IntrinsicElements { [name: string]: ElementProps }
  interface ElementChildrenAttribute { children: {} }
}
declare function t(key: string, fallback?: string): string
declare function local<T extends object>(key: string, initial: T): T
declare function emit(action: string, value?: number): void
declare function send(event: Record<string, unknown>): void
declare function command(name: string, data?: Record<string, unknown>): void
declare function virtualize<T>(id: string, items: T[], rowHeight: number, count: number,
  render: (item: T, index: number) => JSX.Element, overscan?: number,
  keyOf?: (item: T, index: number) => Key): JSX.Element[]
