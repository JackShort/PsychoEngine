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
  /** Set while a screen reader listens to the desktop player on Windows. */
  screenReader?: boolean
  variables: Record<string, string>
}
interface XrDisplayState {
  supported: boolean
  active: boolean
  space?: "local" | "local-floor"
  pending?: boolean
  diegetic?: boolean
  hands?: { left?: boolean, right?: boolean }
}
type QualityMode = "auto" | "mobile" | "compact" | "standard" | "high" | "ultra"
type ScalabilityLevel = "auto" | "low" | "medium" | "high"
type AoSetting = "auto" | "off" | "low" | "high"
type ToggleSetting = "auto" | "off" | "on"
type VsyncMode = "on" | "adaptive" | "off"
interface GraphicsSettingsState {
  shadows: ScalabilityLevel
  ambientOcclusion: AoSetting
  reflections: ScalabilityLevel
  geometry: ScalabilityLevel
  surfaceDetail: ScalabilityLevel
  postProcess: ScalabilityLevel
  bloom: ToggleSetting
  motionBlur: ToggleSetting
  depthOfField: ToggleSetting
  outerSunCascade: ToggleSetting
  distantCasterLod: ToggleSetting
  extendedLightGrid: ToggleSetting
  tsrSharpening: ToggleSetting
  customized: boolean
}
interface GraphicsSettingsPatch {
  shadows?: ScalabilityLevel
  ambientOcclusion?: AoSetting
  reflections?: ScalabilityLevel
  geometry?: ScalabilityLevel
  surfaceDetail?: ScalabilityLevel
  postProcess?: ScalabilityLevel
  bloom?: ToggleSetting | boolean
  motionBlur?: ToggleSetting | boolean
  depthOfField?: ToggleSetting | boolean
  outerSunCascade?: ToggleSetting | boolean
  distantCasterLod?: ToggleSetting | boolean
  extendedLightGrid?: ToggleSetting | boolean
  tsrSharpening?: ToggleSetting | boolean
  reset?: boolean
}
interface DisplayState {
  profile?: string
  quality?: QualityMode | string
  qualityModes?: readonly QualityMode[]
  outputResolution?: string
  outputResolutions?: readonly string[]
  outputSize?: readonly [number, number]
  resolution?: "auto" | number
  scale?: number
  antiAliasing?: "tsr" | "fxaa" | "off"
  antiAliasingModes?: readonly ("tsr" | "fxaa" | "off")[]
  frameLimit?: "auto" | number
  targetHz?: number
  output?: Readonly<{ requested: "auto" | "sdr" | "hdr", mode: "sdr" | "hdr" }>
  vsync?: VsyncMode
  vsyncModes?: readonly VsyncMode[]
  shadowCacheMiB?: "auto" | number
  graphics?: Readonly<GraphicsSettingsState>
  graphicsOptions?: Readonly<Record<string, readonly string[]>>
  relief?: Readonly<{ tier: number, label: string, disabled: readonly string[] }> | null
  windowMode?: "windowed" | "borderless" | "fullscreen"
  windowModes?: readonly string[]
  windowPending?: boolean
  windowError?: string | null
  xr?: XrDisplayState
  [field: string]: unknown
}
/** What is printed on a controller's buttons. */
interface ButtonNames {
  /** "other" is a maker nobody knows. Its buttons are named like those of "xbox". */
  family: "xbox" | "playstation" | "nintendo" | "other"
  /** The names of the 16 buttons, by the numbers that `button` has in the controls. */
  buttons: readonly string[]
}
interface InterfaceView<State = Record<string, unknown>, Gameplay = Record<string, unknown>> {
  game: Readonly<{ tick: number, phase: string, title: string, state: Gameplay,
    hud: Record<string, unknown>, outcome?: unknown,
    display?: Readonly<DisplayState>,
    /** Whether command("quit") can end the game, and whether the player asked to close it. */
    quit?: Readonly<{ supported: boolean, requested: boolean }>,
    /** In the menu after an error: the tick it stopped at. command("load",{slot:"recovery"}) goes on from there.
     *  With `continues` so does command("load"), because the last save is of the same run or there is none. */
    recovery?: Readonly<{ tick: number, continues: boolean }> | null,
    /** A save or a replay that takes a moment to open, and how far it is. command("cancelLoad") turns back.
     *  While a view does not read this, the engine shows its own panel. */
    opening?: Readonly<{ kind: "load" | "replay", slot: string, tick: number, ticks: number }> | null,
    /** The controller that was used last, also after a key was pressed. Null without one. `inUse` is
     *  false while the keyboard, the mouse or a finger gave the last input. With several seats, `seats`
     *  has the controller of each, or null. */
    controller?: Readonly<ButtonNames & { inUse: boolean, seats?: readonly (Readonly<ButtonNames> | null)[] }> | null,
    [field: string]: unknown }>
  state: State
  viewport: Viewport
  focus: string
  hover: string
  /** The element being dragged or carried, and the drop target under it. */
  drag: string
  over: string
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
interface DiegeticPanelConfig {
  mode?: "auto" | "always" | "off"
  distance?: number
  width?: number
  height?: number
  curvatureRadius?: number
  segments?: number
  depth?: "always" | "scene"
  twoSided?: boolean
  follow?: "anchor" | "head"
}
interface TextSelection {
  /** Directed extended grapheme offsets in the committed input value. */
  anchor: number
  caret: number
  /** At a soft wrap, the caret stays at the end of the upper line. */
  upstream?: boolean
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
    /** Physical Control, Shift, Alt/Option and Meta/Command at event time. */
    ctrl?: boolean, shift?: boolean, alt?: boolean, meta?: boolean,
    /** On a pointer, control includes both Control and Command. */
    control?: boolean, button?: number,
    selection?: TextSelection, anchor?: number, caret?: number,
    checked?: boolean, value?: unknown, previous?: unknown,
    /** A slider's position, or [x, y] inside the element a drop landed on. */
    fraction?: number | Point, delta?: number, offset?: number, hit?: string, device?: string,
    /** select and tabs changes. */
    index?: number, label?: string, tab?: string,
    /** onDismiss: what asked the dialog to close. */
    reason?: "escape" | "back" | "backdrop",
    /** Drag and drop: the source's dragKind and dragData, how it was moved, and whether it landed. */
    kind?: string | null, data?: unknown, input?: "pointer" | "touch" | "keyboard" | "gamepad" | "xr", dropped?: boolean,
    hand?: "left" | "right" | "head",
    world?: Position3, ray?: { origin: Position3, direction: Position3 },
    surface?: { id: string, uv: Point, local: Point, point: Position3, distance?: number }, [field: string]: unknown }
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
  value?: string | number | boolean | Record<string, unknown> | unknown[]
  /** input and textarea: shown while the value is empty. */
  placeholder?: string
  /** textarea: "enter" submits on Enter and breaks the line on Shift+Enter. */
  submit?: "enter"
  min?: number
  max?: number
  step?: number
  orientation?: "horizontal" | "vertical"
  modal?: boolean
  /** dialog: a press on the dialog's own surface also asks to dismiss it. */
  backdrop?: boolean
  /** Arrows and the D-pad move focus by position among the controls inside. */
  spatial?: boolean
  /** tabs: "manual" moves focus with the arrows and selects on Enter. */
  activation?: "auto" | "manual"
  /** tabpanel: the id of its tabs element. `value` names its tab. */
  tabs?: string
  stopPropagation?: boolean
  draggable?: boolean
  dropTarget?: boolean
  /** A draggable's category and payload, and the categories a drop target takes. */
  dragKind?: string
  dragData?: unknown
  accepts?: string | string[]
  /** icon: text read in place of the image, and whether it takes the text colour. */
  alt?: string
  tint?: boolean
  src?: string
  slice?: number
  world?: Position3
  meters?: number
  surface?: WorldSurface
  depth?: "always" | "scene"
  /** Mark a button as a synchronous WebXR gesture trigger ("enter" | "exit" | "recenter"). */
  xr?: "enter" | "exit" | "recenter"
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
  onDragStart?: string
  onDragEnd?: string
  onDragEnter?: string
  onDragLeave?: string
  onDismiss?: string
  onCancel?: string
  onHover?: string
  [name: string]: unknown
}
declare namespace JSX {
  interface Element { tag: string, props: ElementProps, children: Element[], text: string, source: string,
    /** Inline content of rich text: strings and span, icon or br elements in order. */
    runs?: (string | Element)[] }
  interface IntrinsicAttributes { key?: Key }
  interface IntrinsicElements { [name: string]: ElementProps }
  interface ElementChildrenAttribute { children: {} }
}
declare function t(key: string, fallback?: string): string
declare function local<T extends object>(key: string, initial: T): T
declare function emit(action: string, value?: number): void
declare function send(event: Record<string, unknown>): void
declare function command(name: "xr", data?: {
  exit?: boolean, enter?: boolean, recenter?: boolean,
  snapTurn?: number, angleDeg?: number,
  diegetic?: DiegeticPanelConfig,
  comfort?: { snapTurn?: boolean, snapAngleDeg?: number, snapDeadzone?: number, snapCooldownMs?: number },
}): void
/** End the game. `hold` keeps the window open for a question, `cancel` answers it with no. */
declare function command(name: "quit", data?: { hold?: boolean, cancel?: boolean }): void
/** Configure independent per-category graphics scalability overrides (persisted locally). */
declare function command(name: "graphics", data: GraphicsSettingsPatch): void
/** Select overall quality tier (`auto` detects from hardware). Resets custom graphics overrides unless `keepOverrides: true`. */
declare function command(name: "quality", data: { mode: QualityMode, keepOverrides?: boolean }): void
declare function command(name: "outputResolution", data: { mode: string }): void
declare function command(name: "resolution", data: { scale: "auto" | number }): void
declare function command(name: "antiAliasing", data: { mode: "tsr" | "fxaa" | "off" }): void
declare function command(name: "frameLimit", data: { hz: "auto" | number }): void
declare function command(name: "vsync", data: { mode: VsyncMode }): void
declare function command(name: "output", data: { mode: "auto" | "sdr" | "hdr" }): void
declare function command(name: "shadowCache", data: { mib: "auto" | number }): void
declare function command(name: string, data?: Record<string, unknown>): void
declare function virtualize<T>(id: string, items: T[], rowHeight: number, count: number,
  render: (item: T, index: number) => JSX.Element, overscan?: number,
  keyOf?: (item: T, index: number) => Key): JSX.Element[]
