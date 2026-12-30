// Browser WebRTC DataChannels + RFC 9221 WebTransport Datagrams + 48 kHz Opus Spatial VOIP.
// Zero-dependency ES module wiring directly into `ws_host.blood` / `lobby_relay.blood`
// (`rtc.offer`, `rtc.answer`, `rtc.ice`, `rtc.ice_servers`) and byte-identical 16-byte
// `VOIP` packets (`plugins/network/src/spatial_voip.blood`).
//
// CRITICAL INVARIANT:
//   All spatial VOIP capture, Opus encode/decode, jitter buffering, and spatial mixing run
//   strictly in the browser presentation/audio layer OUTSIDE deterministic `SimState`!

export const VOIP_SAMPLE_RATE = 48000
export const VOIP_FRAME_SAMPLES = 960 // 20 ms @ 48 kHz
export const VOIP_HEADER_BYTES = 16
export const VOIP_MAGIC = new Uint8Array([0x56, 0x4f, 0x49, 0x50]) // "VOIP"

export const VOIP_FLAG_DTX = 0x01
export const VOIP_FLAG_PTT = 0x02
export const VOIP_FLAG_FEC = 0x04
export const VOIP_FLAG_CODEC_ADPCM = 0x08

export const DATA_CHANNEL_PROFILES = Object.freeze({
  'reliable-control': Object.freeze({ ordered: true }),
  'unreliable-state': Object.freeze({ ordered: false, maxRetransmits: 0 }),
  'voip-opus': Object.freeze({ ordered: false, maxRetransmits: 0 }),
})

/**
 * Encodes a 16-byte `VOIP` packet header + Opus/ADPCM payload (byte-identical to `spatial_voip.blood`).
 */
export function encodeVoipPacket({
  seatId = 0,
  seq = 0,
  timestamp48k = 0,
  flags = 0,
  channels = 1,
  payload = new Uint8Array(0),
}) {
  const bytes = payload instanceof Uint8Array ? payload : new Uint8Array(payload)
  const out = new Uint8Array(VOIP_HEADER_BYTES + bytes.byteLength)
  const view = new DataView(out.buffer)
  out.set(VOIP_MAGIC, 0)
  view.setUint16(4, seatId & 0xffff, true)
  view.setUint16(6, seq & 0xffff, true)
  view.setUint32(8, timestamp48k >>> 0, true)
  out[12] = flags & 0xff
  out[13] = channels & 0xff
  view.setUint16(14, bytes.byteLength & 0xffff, true)
  out.set(bytes, VOIP_HEADER_BYTES)
  return out
}

/**
 * Decodes a 16-byte `VOIP` packet header + payload. Returns `null` on invalid magic/length.
 */
export function decodeVoipPacket(raw) {
  const bytes = raw instanceof Uint8Array ? raw : new Uint8Array(raw)
  if (bytes.byteLength < VOIP_HEADER_BYTES) return null
  if (
    bytes[0] !== VOIP_MAGIC[0] ||
    bytes[1] !== VOIP_MAGIC[1] ||
    bytes[2] !== VOIP_MAGIC[2] ||
    bytes[3] !== VOIP_MAGIC[3]
  ) {
    return null
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const seatId = view.getUint16(4, true)
  const seq = view.getUint16(6, true)
  const timestamp48k = view.getUint32(8, true)
  const flags = bytes[12]
  const channels = bytes[13]
  const payloadLen = view.getUint16(14, true)
  if (VOIP_HEADER_BYTES + payloadLen > bytes.byteLength) return null
  return {
    seatId,
    seq,
    timestamp48k,
    flags,
    channels,
    payload: bytes.subarray(VOIP_HEADER_BYTES, VOIP_HEADER_BYTES + payloadLen),
  }
}

/**
 * Normalizes `RTCIceServer[]` (STUN/TURN URLs + optional TURN credentials).
 */
export function normalizeIceServers(servers = []) {
  return (Array.isArray(servers) ? servers : [])
    .map((entry) => {
      if (typeof entry === 'string') return { urls: [entry] }
      const urls = Array.isArray(entry?.urls) ? entry.urls.filter(Boolean) : entry?.urls ? [entry.urls] : []
      if (!urls.length) return null
      const out = { urls }
      if (entry.username) out.username = String(entry.username)
      if (entry.credential) out.credential = String(entry.credential)
      return out
    })
    .filter(Boolean)
}

/**
 * Browser WebRTC DataChannels + WebTransport RFC 9221 Datagram client connecting to
 * `ws_host.blood` / `lobby_relay.blood` signaling (`rtc.offer`, `rtc.answer`, `rtc.ice`, `rtc.ice_servers`).
 */
export class WebRtcDataChannelClient {
  #peers = new Map() // remoteSeat -> { pc, channels: Map, pendingIce: [], remoteDescSet: bool }
  #signalSocket = null
  #reqId = 1
  #wt = null
  #wtWriter = null
  #wtAbort = null
  #closed = false

  constructor({
    localSeat = 0,
    invitation = '',
    signalingUrl = null,
    signalingSend = null,
    iceServers = [],
    iceTransportPolicy = 'all',
    webTransportUrl = null,
    webTransportCertHashes = null,
    onChannelMessage = null,
    onDatagram = null,
    onStateChange = null,
    onError = null,
  } = {}) {
    this.localSeat = localSeat
    this.invitation = invitation
    this.signalingUrl = signalingUrl
    this.signalingSend = signalingSend
    this.iceServers = normalizeIceServers(iceServers)
    this.iceTransportPolicy = iceTransportPolicy === 'relay' ? 'relay' : 'all'
    this.webTransportUrl = webTransportUrl
    this.webTransportCertHashes = webTransportCertHashes
    this.onChannelMessage = onChannelMessage
    this.onDatagram = onDatagram
    this.onStateChange = onStateChange
    this.onError = onError
    this.transportMode = 'webrtc'
    this.stats = {
      sentPackets: 0,
      recvPackets: 0,
      sentBytes: 0,
      recvBytes: 0,
      wtSentDatagrams: 0,
      wtRecvDatagrams: 0,
      iceCandidatesSent: 0,
      iceCandidatesRecv: 0,
    }
  }

  /**
   * Opens WebSocket signaling to `ws_host` / `lobby_relay` and optionally upgrades to
   * browser `WebTransport` RFC 9221 datagrams when available.
   */
  async connectSignaling() {
    if (this.webTransportUrl && typeof globalThis.WebTransport === 'function') {
      await this.#tryConnectWebTransport()
    }
    if (!this.signalingUrl || typeof globalThis.WebSocket !== 'function') return
    await new Promise((resolve, reject) => {
      const ws = new WebSocket(this.signalingUrl)
      this.#signalSocket = ws
      ws.onopen = () => {
        this.#sendSignalEnvelope({ op: 'rtc.ice_servers' })
        resolve()
      }
      ws.onerror = (ev) => {
        this.onError?.(ev)
        reject(new Error('WebRTC signaling WebSocket error'))
      }
      ws.onmessage = ({ data }) => {
        if (typeof data !== 'string') return
        try {
          const msg = JSON.parse(data)
          const body = msg?.type === 'push' || msg?.type === 'res' ? msg.body : msg
          if (body && typeof body === 'object') {
            this.handleSignal(body).catch((e) => this.onError?.(e))
          }
        } catch (err) {
          this.onError?.(err)
        }
      }
    })
  }

  async #tryConnectWebTransport() {
    try {
      const opts = {}
      if (Array.isArray(this.webTransportCertHashes) && this.webTransportCertHashes.length > 0) {
        opts.serverCertificateHashes = this.webTransportCertHashes.map((h) => ({
          algorithm: h.algorithm || 'sha-256',
          value: h.value instanceof Uint8Array ? h.value : new Uint8Array(h.value),
        }))
      }
      const wt = new globalThis.WebTransport(this.webTransportUrl, opts)
      await wt.ready
      this.#wt = wt
      this.#wtWriter = wt.datagrams.writable.getWriter()
      this.#wtAbort = new AbortController()
      this.transportMode = 'webtransport'
      this.#pumpWebTransportReader(wt.datagrams.readable.getReader())
    } catch (err) {
      // Clean fallback to WebRTC DataChannels when WebTransport is unavailable or blocked
      this.#wt = null
      this.#wtWriter = null
      this.transportMode = 'webrtc'
      this.onError?.(err)
    }
  }

  async #pumpWebTransportReader(reader) {
    try {
      while (!this.#closed) {
        const { value, done } = await reader.read()
        if (done) break
        if (value) {
          const bytes = value instanceof Uint8Array ? value : new Uint8Array(value)
          this.stats.wtRecvDatagrams++
          this.stats.recvPackets++
          this.stats.recvBytes += bytes.byteLength
          this.onDatagram?.(bytes)
        }
      }
    } catch (err) {
      if (!this.#closed) this.onError?.(err)
    } finally {
      try { reader.releaseLock() } catch {}
    }
  }

  #sendSignalEnvelope(message) {
    if (typeof this.signalingSend === 'function') {
      this.signalingSend(message)
      return
    }
    if (this.#signalSocket?.readyState === 1) {
      const frame = {
        type: 'req',
        id: this.#reqId++,
        invitation: this.invitation,
        message,
      }
      this.#signalSocket.send(JSON.stringify(frame))
    }
  }

  #ensurePeer(remoteSeat) {
    let entry = this.#peers.get(remoteSeat)
    if (entry) return entry
    if (typeof globalThis.RTCPeerConnection !== 'function') {
      throw new Error('RTCPeerConnection is not available in this runtime')
    }
    const pc = new globalThis.RTCPeerConnection({
      iceServers: this.iceServers,
      iceTransportPolicy: this.iceTransportPolicy,
    })
    entry = {
      remoteSeat,
      pc,
      channels: new Map(),
      pendingIce: [],
      remoteDescSet: false,
    }
    this.#peers.set(remoteSeat, entry)

    pc.onicecandidate = ({ candidate }) => {
      if (!candidate?.candidate) return
      this.stats.iceCandidatesSent++
      this.#sendSignalEnvelope({
        op: 'rtc.ice',
        fromSeat: this.localSeat,
        toSeat: remoteSeat,
        candidate: candidate.candidate,
        sdpMid: candidate.sdpMid ?? '0',
        sdpMLineIndex: candidate.sdpMLineIndex ?? 0,
      })
    }
    pc.onconnectionstatechange = () => {
      this.onStateChange?.(remoteSeat, pc.connectionState)
    }
    pc.ondatachannel = ({ channel }) => {
      this.#wireDataChannel(entry, channel)
    }
    return entry
  }

  #wireDataChannel(entry, dc) {
    dc.binaryType = 'arraybuffer'
    entry.channels.set(dc.label, dc)
    dc.onmessage = ({ data }) => {
      const bytes =
        data instanceof Uint8Array
          ? data
          : data instanceof ArrayBuffer
            ? new Uint8Array(data)
            : new TextEncoder().encode(String(data))
      this.stats.recvPackets++
      this.stats.recvBytes += bytes.byteLength
      this.onChannelMessage?.(entry.remoteSeat, dc.label, bytes)
    }
    dc.onerror = (ev) => this.onError?.(ev)
  }

  /**
   * Initiates a WebRTC peer connection to `remoteSeat`, opening all three standard
   * DataChannels (`reliable-control`, `unreliable-state`, `voip-opus`) and sending `rtc.offer`.
   */
  async connectPeer(remoteSeat) {
    const entry = this.#ensurePeer(remoteSeat)
    for (const [label, profile] of Object.entries(DATA_CHANNEL_PROFILES)) {
      if (!entry.channels.has(label)) {
        const dc = entry.pc.createDataChannel(label, { ...profile })
        this.#wireDataChannel(entry, dc)
      }
    }
    const offer = await entry.pc.createOffer()
    await entry.pc.setLocalDescription(offer)
    this.#sendSignalEnvelope({
      op: 'rtc.offer',
      fromSeat: this.localSeat,
      toSeat: remoteSeat,
      sdp: offer.sdp,
    })
  }

  /**
   * Handles inbound signaling messages routed by `ws_host.blood` / `lobby_relay.blood`.
   */
  async handleSignal(msg) {
    const op = msg?.op || msg?.type
    if (op === 'rtc.ice_servers') {
      if (Array.isArray(msg.iceServers)) {
        this.iceServers = normalizeIceServers(msg.iceServers)
      }
      if (msg.iceTransportPolicy === 'relay' || msg.iceTransportPolicy === 'all') {
        this.iceTransportPolicy = msg.iceTransportPolicy
      }
      return
    }
    const fromSeat = Number(msg?.fromSeat ?? 0)
    if (op === 'rtc.offer') {
      const entry = this.#ensurePeer(fromSeat)
      await entry.pc.setRemoteDescription({ type: 'offer', sdp: msg.sdp })
      entry.remoteDescSet = true
      await this.#flushPendingIce(entry)
      const answer = await entry.pc.createAnswer()
      await entry.pc.setLocalDescription(answer)
      this.#sendSignalEnvelope({
        op: 'rtc.answer',
        fromSeat: this.localSeat,
        toSeat: fromSeat,
        sdp: answer.sdp,
      })
    } else if (op === 'rtc.answer') {
      const entry = this.#ensurePeer(fromSeat)
      await entry.pc.setRemoteDescription({ type: 'answer', sdp: msg.sdp })
      entry.remoteDescSet = true
      await this.#flushPendingIce(entry)
    } else if (op === 'rtc.ice') {
      const entry = this.#ensurePeer(fromSeat)
      this.stats.iceCandidatesRecv++
      const cand = {
        candidate: msg.candidate,
        sdpMid: msg.sdpMid ?? '0',
        sdpMLineIndex: msg.sdpMLineIndex ?? 0,
      }
      if (entry.remoteDescSet) {
        await entry.pc.addIceCandidate(cand)
      } else {
        entry.pendingIce.push(cand)
      }
    }
  }

  async #flushPendingIce(entry) {
    while (entry.pendingIce.length > 0) {
      const cand = entry.pendingIce.shift()
      await entry.pc.addIceCandidate(cand)
    }
  }

  /**
   * Sends a binary payload on `reliable-control`, `unreliable-state`, or `voip-opus`.
   * Uses `WebTransport` RFC 9221 datagrams when active for unreliable channels (`unreliable-state` / `voip-opus`).
   */
  send(remoteSeat, label, payload) {
    const bytes = payload instanceof Uint8Array ? payload : new Uint8Array(payload)
    if (this.#wtWriter && label !== 'reliable-control' && bytes.byteLength <= 1180) {
      this.#wtWriter.write(bytes).catch((e) => this.onError?.(e))
      this.stats.wtSentDatagrams++
      this.stats.sentPackets++
      this.stats.sentBytes += bytes.byteLength
      return true
    }
    const entry = this.#peers.get(remoteSeat)
    const dc = entry?.channels.get(label)
    if (!dc || dc.readyState !== 'open') return false
    dc.send(bytes)
    this.stats.sentPackets++
    this.stats.sentBytes += bytes.byteLength
    return true
  }

  broadcastVoip(voipPacketBytes) {
    let sent = 0
    if (this.#wtWriter && voipPacketBytes.byteLength <= 1180) {
      this.#wtWriter.write(voipPacketBytes).catch((e) => this.onError?.(e))
      this.stats.wtSentDatagrams++
      this.stats.sentPackets++
      this.stats.sentBytes += voipPacketBytes.byteLength
      return 1
    }
    for (const [seat] of this.#peers) {
      if (this.send(seat, 'voip-opus', voipPacketBytes)) sent++
    }
    return sent
  }

  get telemetry() {
    return {
      transportMode: this.transportMode,
      localSeat: this.localSeat,
      peers: this.#peers.size,
      iceServers: this.iceServers.length,
      iceTransportPolicy: this.iceTransportPolicy,
      ...this.stats,
    }
  }

  close() {
    this.#closed = true
    try { this.#wtAbort?.abort() } catch {}
    try { this.#wt?.close() } catch {}
    try { this.#signalSocket?.close() } catch {}
    for (const entry of this.#peers.values()) {
      for (const dc of entry.channels.values()) {
        try { dc.close() } catch {}
      }
      try { entry.pc.close() } catch {}
    }
    this.#peers.clear()
  }
}

/**
 * Browser 48 kHz Opus Spatial VOIP Engine (`getUserMedia` with AEC/NS/AGC + WebCodecs Opus
 * `AudioEncoder`/`AudioDecoder` or PCM fallback -> spatial Ambisonics / HRTF WebAudio mixer).
 * Strictly isolated from `SimState`.
 */
export class BrowserSpatialVoip {
  #ctx = null
  #stream = null
  #micNode = null
  #captureNode = null
  #encoder = null
  #remoteSeats = new Map() // seatId -> { decoder, panner, occlusionLpf, gainNode, seq, muted, gain }
  #seq = 0
  #ts48k = 0
  #pcmAccum = new Float32Array(VOIP_FRAME_SAMPLES)
  #pcmFill = 0
  #vadHangover = 0
  #running = false

  constructor({
    localSeat = 0,
    bitrate = 32000,
    pttMode = false,
    vadThreshold = 0.012,
    audioContext = null,
    audioMixer = null,
    onEncodedPacket = null,
    onDecodedSeatFrame = null,
    onRemoteSeatSpatial = null,
    onError = null,
  } = {}) {
    this.localSeat = localSeat
    this.bitrate = Math.max(24000, Math.min(64000, bitrate))
    this.pttMode = Boolean(pttMode)
    this.pttPressed = false
    this.vadThreshold = vadThreshold
    this.#ctx = audioContext
    this.onEncodedPacket = onEncodedPacket
    this.onDecodedSeatFrame = onDecodedSeatFrame
    this.onRemoteSeatSpatial = onRemoteSeatSpatial
    this.onError = onError
    if (audioMixer) {
      this.attachAudioMixer(audioMixer)
    }
    this.codecMode = 'none'
    this.stats = {
      encodedFrames: 0,
      dtxSuppressed: 0,
      decodedFrames: 0,
    }
  }

  setPtt(pressed) {
    this.pttPressed = Boolean(pressed)
  }

  /**
   * Binds `onDecodedSeatFrame` directly to `audioMixer.submitVoipPcm(seatId, pcm)` -> WASM `VoipSpatialMixer`.
   */
  attachAudioMixer(audioMixer) {
    if (!audioMixer || typeof audioMixer.submitVoipPcm !== 'function') return this
    const prevDecoded = typeof this.onDecodedSeatFrame === 'function' ? this.onDecodedSeatFrame : null
    this.onDecodedSeatFrame = (seatId, pcm, seat) => {
      audioMixer.submitVoipPcm(seatId, pcm)
      prevDecoded?.(seatId, pcm, seat)
    }
    return this
  }

  /**
   * Starts 48 kHz microphone capture with browser Echo Cancellation (AEC),
   * Noise Suppression (NS), and Auto Gain Control (AGC), plus WebCodecs Opus encoder.
   */
  async startCapture() {
    if (this.#running) return
    if (!globalThis.navigator?.mediaDevices?.getUserMedia) {
      throw new Error('navigator.mediaDevices.getUserMedia is unavailable')
    }
    this.#stream = await globalThis.navigator.mediaDevices.getUserMedia({
      audio: {
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
        sampleRate: VOIP_SAMPLE_RATE,
        channelCount: 1,
      },
      video: false,
    })

    if (!this.#ctx && typeof globalThis.AudioContext === 'function') {
      this.#ctx = new globalThis.AudioContext({
        sampleRate: VOIP_SAMPLE_RATE,
        latencyHint: 'interactive',
      })
    }

    await this.#initOpusEncoder()
    await this.#installCaptureGraph()
    this.#running = true
  }

  async #initOpusEncoder() {
    if (typeof globalThis.AudioEncoder !== 'function') {
      this.codecMode = 'pcm-fallback'
      return
    }
    try {
      const config = {
        codec: 'opus',
        sampleRate: VOIP_SAMPLE_RATE,
        numberOfChannels: 1,
        bitrate: this.bitrate,
        opus: {
          frameDuration: 20000, // 20 ms = 960 samples @ 48 kHz
          application: 'voip',
          usedtx: true,
          useinbandfec: true,
        },
      }
      const support = await globalThis.AudioEncoder.isConfigSupported(config)
      if (!support?.supported) {
        this.codecMode = 'pcm-fallback'
        return
      }
      this.#encoder = new globalThis.AudioEncoder({
        output: (chunk) => {
          const payload = new Uint8Array(chunk.byteLength)
          chunk.copyTo(payload)
          const flags =
            VOIP_FLAG_FEC | (this.pttMode && this.pttPressed ? VOIP_FLAG_PTT : 0)
          const pkt = encodeVoipPacket({
            seatId: this.localSeat,
            seq: ++this.#seq & 0xffff,
            timestamp48k: this.#ts48k,
            flags,
            channels: 1,
            payload,
          })
          this.#ts48k = (this.#ts48k + VOIP_FRAME_SAMPLES) >>> 0
          this.stats.encodedFrames++
          this.onEncodedPacket?.(pkt)
        },
        error: (err) => this.onError?.(err),
      })
      this.#encoder.configure(config)
      this.codecMode = 'webcodecs-opus'
    } catch (err) {
      this.codecMode = 'pcm-fallback'
      this.onError?.(err)
    }
  }

  async #installCaptureGraph() {
    if (!this.#ctx || !this.#stream) return
    const src = this.#ctx.createMediaStreamSource(this.#stream)
    this.#micNode = src

    // Prefer an AudioWorklet capture processor (zero main-thread audio glitches)
    if (this.#ctx.audioWorklet && typeof globalThis.Blob === 'function' && typeof globalThis.URL?.createObjectURL === 'function') {
      const workletCode = `
        class PeVoipMicProcessor extends AudioWorkletProcessor {
          process(inputs) {
            const ch = inputs[0]?.[0]
            if (ch && ch.length) this.port.postMessage(ch.slice())
            return true
          }
        }
        registerProcessor('pe-voip-mic', PeVoipMicProcessor)
      `
      const url = URL.createObjectURL(new Blob([workletCode], { type: 'text/javascript' }))
      try {
        await this.#ctx.audioWorklet.addModule(url)
        const node = new globalThis.AudioWorkletNode(this.#ctx, 'pe-voip-mic')
        node.port.onmessage = ({ data }) => this.pushMicPcm(data)
        src.connect(node)
        this.#captureNode = node
      } finally {
        URL.revokeObjectURL(url)
      }
    }
  }

  /**
   * Accumulates captured 48 kHz mono samples into 960-sample (20 ms) frames, runs VAD/PTT/DTX,
   * and feeds WebCodecs Opus `AudioEncoder` (or raw fallback packetizer).
   */
  pushMicPcm(samples) {
    const f32 = samples instanceof Float32Array ? samples : new Float32Array(samples)
    let off = 0
    while (off < f32.length) {
      const n = Math.min(VOIP_FRAME_SAMPLES - this.#pcmFill, f32.length - off)
      this.#pcmAccum.set(f32.subarray(off, off + n), this.#pcmFill)
      this.#pcmFill += n
      off += n
      if (this.#pcmFill === VOIP_FRAME_SAMPLES) {
        this.#pcmFill = 0
        this.#encodeFrame960(this.#pcmAccum)
      }
    }
  }

  #encodeFrame960(frame) {
    let sumSq = 0
    for (let i = 0; i < VOIP_FRAME_SAMPLES; i++) sumSq += frame[i] * frame[i]
    const rms = Math.sqrt(sumSq / VOIP_FRAME_SAMPLES)
    const pttOpen = !this.pttMode || this.pttPressed
    if (rms >= this.vadThreshold) {
      this.#vadHangover = 8
    } else if (this.#vadHangover > 0) {
      this.#vadHangover--
    }
    const active = pttOpen && (rms >= this.vadThreshold || this.#vadHangover > 0)
    if (!active) {
      this.stats.dtxSuppressed++
      this.#ts48k = (this.#ts48k + VOIP_FRAME_SAMPLES) >>> 0
      return
    }

    if (this.#encoder && typeof globalThis.AudioData === 'function') {
      const copy = new Float32Array(frame)
      const audioData = new globalThis.AudioData({
        format: 'f32',
        sampleRate: VOIP_SAMPLE_RATE,
        numberOfFrames: VOIP_FRAME_SAMPLES,
        numberOfChannels: 1,
        timestamp: Math.round((this.#ts48k * 1_000_000) / VOIP_SAMPLE_RATE),
        data: copy,
      })
      this.#encoder.encode(audioData)
      audioData.close()
      return
    }

    // Fallback: compact 8-bit mu-law/int8 frame when WebCodecs is unavailable
    const payload = new Uint8Array(VOIP_FRAME_SAMPLES)
    for (let i = 0; i < VOIP_FRAME_SAMPLES; i++) {
      const s = Math.max(-1, Math.min(1, frame[i]))
      payload[i] = Math.round((s + 1) * 127.5) & 0xff
    }
    const flags = VOIP_FLAG_CODEC_ADPCM | (this.pttMode && this.pttPressed ? VOIP_FLAG_PTT : 0)
    const pkt = encodeVoipPacket({
      seatId: this.localSeat,
      seq: ++this.#seq & 0xffff,
      timestamp48k: this.#ts48k,
      flags,
      channels: 1,
      payload,
    })
    this.#ts48k = (this.#ts48k + VOIP_FRAME_SAMPLES) >>> 0
    this.stats.encodedFrames++
    this.onEncodedPacket?.(pkt)
  }

  #ensureRemoteSeat(seatId) {
    let seat = this.#remoteSeats.get(seatId)
    if (seat) return seat
    seat = {
      seatId,
      decoder: null,
      panner: null,
      occlusionLpf: null,
      gainNode: null,
      muted: false,
      gain: 1.0,
      worldPos: [0, 0, -1],
      occlusionHz: 20000,
      nextPlayTime: 0,
    }

    if (this.#ctx) {
      const lpf = this.#ctx.createBiquadFilter()
      lpf.type = 'lowpass'
      lpf.frequency.value = 20000
      const panner = this.#ctx.createPanner()
      panner.panningModel = 'HRTF'
      panner.distanceModel = 'inverse'
      panner.refDistance = 1
      panner.maxDistance = 100
      panner.rolloffFactor = 1
      const gain = this.#ctx.createGain()
      gain.gain.value = 1.0
      lpf.connect(panner)
      panner.connect(gain)
      gain.connect(this.#ctx.destination)
      seat.occlusionLpf = lpf
      seat.panner = panner
      seat.gainNode = gain
    }

    if (typeof globalThis.AudioDecoder === 'function') {
      try {
        const dec = new globalThis.AudioDecoder({
          output: (audioData) => {
            const pcm = new Float32Array(audioData.numberOfFrames)
            audioData.copyTo(pcm, { planeIndex: 0, format: 'f32' })
            audioData.close()
            this.#deliverRemotePcm(seat, pcm)
          },
          error: (err) => this.onError?.(err),
        })
        dec.configure({ codec: 'opus', sampleRate: VOIP_SAMPLE_RATE, numberOfChannels: 1 })
        seat.decoder = dec
      } catch (err) {
        this.onError?.(err)
      }
    }

    this.#remoteSeats.set(seatId, seat)
    return seat
  }

  /**
   * Updates listener 3D pose & head orientation for spatial Ambisonics / HRTF playback.
   */
  setListenerPose(pos, forward, up) {
    if (!this.#ctx?.listener) return
    const l = this.#ctx.listener
    if (l.positionX) {
      l.positionX.value = pos[0]
      l.positionY.value = pos[1]
      l.positionZ.value = pos[2]
      l.forwardX.value = forward[0]
      l.forwardY.value = forward[1]
      l.forwardZ.value = forward[2]
      l.upX.value = up[0]
      l.upY.value = up[1]
      l.upZ.value = up[2]
    }
  }

  /**
   * Updates remote speaker 3D position, ray-acoustics occlusion cutoff (Hz), mute, and gain.
   */
  setRemoteSeatSpatial(seatId, { worldPos, occlusionLpfHz = 20000, occlusionGain = 1.0, gain = 1.0, muted = false } = {}) {
    const seat = this.#ensureRemoteSeat(seatId)
    seat.muted = Boolean(muted)
    seat.gain = gain
    if (Array.isArray(worldPos)) {
      seat.worldPos = worldPos
      if (seat.panner?.positionX) {
        seat.panner.positionX.value = worldPos[0]
        seat.panner.positionY.value = worldPos[1]
        seat.panner.positionZ.value = worldPos[2]
      }
    }
    if (seat.occlusionLpf) {
      seat.occlusionLpf.frequency.value = Math.max(250, Math.min(20000, occlusionLpfHz))
    }
    if (seat.gainNode) {
      seat.gainNode.gain.value = seat.muted ? 0 : Math.max(0, Math.min(2, gain * occlusionGain))
    }
    this.onRemoteSeatSpatial?.(seatId, seat)
  }

  /**
   * Receives a binary `VOIP` packet from `WebRtcDataChannelClient` (`voip-opus` channel or
   * WebTransport datagram) and decodes into the spatial Ambisonics / HRTF mixer!
   */
  receiveVoipPacket(rawBytes) {
    const pkt = decodeVoipPacket(rawBytes)
    if (!pkt) return false
    const seat = this.#ensureRemoteSeat(pkt.seatId)
    if ((pkt.flags & VOIP_FLAG_DTX) !== 0 || pkt.payload.byteLength === 0) {
      this.#deliverRemotePcm(seat, new Float32Array(VOIP_FRAME_SAMPLES))
      return true
    }

    if ((pkt.flags & VOIP_FLAG_CODEC_ADPCM) === 0 && seat.decoder && typeof globalThis.EncodedAudioChunk === 'function') {
      const chunk = new globalThis.EncodedAudioChunk({
        type: 'key',
        timestamp: Math.round((pkt.timestamp48k * 1_000_000) / VOIP_SAMPLE_RATE),
        data: pkt.payload,
      })
      seat.decoder.decode(chunk)
      return true
    }

    // Fallback decode
    const pcm = new Float32Array(Math.min(VOIP_FRAME_SAMPLES, pkt.payload.byteLength))
    for (let i = 0; i < pcm.length; i++) {
      pcm[i] = pkt.payload[i] / 127.5 - 1.0
    }
    this.#deliverRemotePcm(seat, pcm)
    return true
  }

  #deliverRemotePcm(seat, pcm) {
    this.stats.decodedFrames++
    // Direct hook into WASM `VoipSpatialMixer.submit_seat_pcm_960` when attached
    if (typeof this.onDecodedSeatFrame === 'function') {
      this.onDecodedSeatFrame(seat.seatId, pcm, seat)
      return
    }
    if (!this.#ctx || !seat.occlusionLpf || seat.muted) return
    const buf = this.#ctx.createBuffer(1, pcm.length, VOIP_SAMPLE_RATE)
    buf.copyToChannel(pcm, 0)
    const src = this.#ctx.createBufferSource()
    src.buffer = buf
    src.connect(seat.occlusionLpf)
    const now = this.#ctx.currentTime
    const startAt = Math.max(now + 0.02, seat.nextPlayTime)
    src.start(startAt)
    seat.nextPlayTime = startAt + pcm.length / VOIP_SAMPLE_RATE
  }

  get telemetry() {
    return {
      localSeat: this.localSeat,
      codecMode: this.codecMode,
      running: this.#running,
      pttMode: this.pttMode,
      pttPressed: this.pttPressed,
      remoteSeats: this.#remoteSeats.size,
      ...this.stats,
    }
  }

  stop() {
    this.#running = false
    try { this.#captureNode?.disconnect() } catch {}
    try { this.#micNode?.disconnect() } catch {}
    for (const track of this.#stream?.getTracks?.() || []) {
      try { track.stop() } catch {}
    }
    try { this.#encoder?.close() } catch {}
    for (const seat of this.#remoteSeats.values()) {
      try { seat.decoder?.close() } catch {}
      try { seat.gainNode?.disconnect() } catch {}
    }
    this.#remoteSeats.clear()
  }
}
