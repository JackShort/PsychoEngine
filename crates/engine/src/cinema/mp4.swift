// Optional AVFoundation delivery adapter. Inputs are a verified PNG sequence
// and optional stereo PCM WAV. The engine has already rendered the film.
import Foundation
import AVFoundation
import CoreGraphics
import CoreVideo
import ImageIO

struct Settings: Decodable {
    let frames, start, width, height: Int
    let sourceWidth, sourceHeight: Int?
    let fps: [Int]
    let audio: Bool
    let samples: Int
    var rate: Double { Double(fps[0]) / Double(fps[1]) }
    func checkGrid(_ index: Int) -> Bool {
        (0..<12).contains { ($0 * (frames - 1) + 5) / 11 == index }
    }
    func stamp(_ index: Int) -> CMTime {
        CMTime(value: Int64(index * fps[1]), timescale: CMTimeScale(fps[0]))
    }
}
struct Fault: Error, CustomStringConvertible {
    let description: String
    init(_ text: String) { description = text }
}
func check(_ ok: Bool, _ reason: String) throws {
    if !ok { throw Fault(reason) }
}
func need<T>(_ x: T?, _ reason: String) throws -> T {
    guard let x else { throw Fault(reason) }
    return x
}

let pcm: [String: Any] = [
    AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: 48000,
    AVNumberOfChannelsKey: 2, AVLinearPCMBitDepthKey: 16,
    AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false,
    AVLinearPCMIsNonInterleaved: false
]
let pixels = kCVPixelFormatType_32BGRA
let color = CGColorSpace(name: CGColorSpace.itur_709)!
let imageInfo = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
let destination = URL(fileURLWithPath: FileManager.default.currentDirectoryPath).appendingPathComponent("delivery.mp4")

func readerFor(_ asset: AVAsset, _ type: AVMediaType, _ format: [String:Any]) throws
    -> (AVAssetReader, AVAssetReaderTrackOutput) {
    let track = try need(asset.tracks(withMediaType: type).first, "missing \(type.rawValue) track")
    let reader = try AVAssetReader(asset: asset)
    let output = AVAssetReaderTrackOutput(track: track, outputSettings: format)
    output.alwaysCopiesSampleData = false
    try check(reader.canAdd(output), "unsupported decoder for \(type.rawValue)")
    reader.add(output)
    try check(reader.startReading(), reader.error?.localizedDescription ?? "cannot start decoder")
    return (reader, output)
}

// Compare a coarse grid of input colors at up to 12 points across the film.
// This also rejects inverted and blank images that have valid timestamps.
func signature(_ image: CVPixelBuffer) -> [Double] {
    var result = [Double]()
    let width = CVPixelBufferGetWidth(image), height = CVPixelBufferGetHeight(image)
    let stride = CVPixelBufferGetBytesPerRow(image)
    let bytes = CVPixelBufferGetBaseAddress(image)!.assumingMemoryBound(to: UInt8.self)
    for row in 0..<6 {
        for col in 0..<8 {
            for channel in 0..<3 {
                var total = 0, count = 0
                for y in Swift.stride(from: row*height/6, to: (row+1)*height/6, by: 4) {
                    for x in Swift.stride(from: col*width/8, to: (col+1)*width/8, by: 4) {
                        total += Int(bytes[y*stride+4*x+channel])
                        count += 1
                    }
                }
                result.append(Double(total)/Double(count))
            }
        }
    }
    return result
}

func append(_ s: Settings, _ index: Int, _ dir: URL, _ stream: AVAssetWriterInputPixelBufferAdaptor) throws -> [Double] {
    let path = dir.appendingPathComponent(String(format: "%06d.png", index + s.start))
    let source = try need(CGImageSourceCreateWithURL(path as CFURL, nil), "missing \(path.lastPathComponent)")
    let frame = try need(CGImageSourceCreateImageAtIndex(source, 0, nil), "PNG decode failed")
    try check(frame.width == (s.sourceWidth ?? s.width) && frame.height == (s.sourceHeight ?? s.height), "incorrect frame extent")
    var target: CVPixelBuffer?
    let pool = try need(stream.pixelBufferPool, "invalid video buffer pool")
    try check(CVPixelBufferPoolCreatePixelBuffer(nil, pool, &target) == kCVReturnSuccess, "cannot allocate video sample")
    let image = try need(target, "missing video target")
    var proof = [Double]()
    do {
        CVPixelBufferLockBaseAddress(image, [])
        defer { CVPixelBufferUnlockBaseAddress(image, []) }
        let ctx = try need(CGContext(data: CVPixelBufferGetBaseAddress(image), width: s.width, height: s.height,
            bitsPerComponent: 8, bytesPerRow: CVPixelBufferGetBytesPerRow(image),
            space: color, bitmapInfo: imageInfo), "no RGB conversion context")
        ctx.setBlendMode(.copy)
        ctx.interpolationQuality = .high
        ctx.draw(frame, in: CGRect(x: 0, y: 0, width: s.width, height: s.height))
        if s.checkGrid(index) { proof = signature(image) }
    }
    CVBufferSetAttachment(image, kCVImageBufferCGColorSpaceKey, color, .shouldPropagate)
    CVBufferSetAttachment(image, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2, .shouldPropagate)
    CVBufferSetAttachment(image, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2, .shouldPropagate)
    CVBufferSetAttachment(image, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, .shouldPropagate)
    try check(stream.append(image, withPresentationTime: s.stamp(index)), "failed video sample \(index)")
    return proof
}

func encode(_ s: Settings, _ dir: URL, _ wav: URL?) throws -> [Int:[Double]] {
    let writer = try AVAssetWriter(outputURL: destination, fileType: .mp4)
    writer.shouldOptimizeForNetworkUse = true
    writer.movieTimeScale = 48000
    let rate = min(90000000, max(1600000, Int(Double(s.width*s.height)*s.rate*0.26)))
    let settings: [String:Any] = [
        AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: s.width, AVVideoHeightKey: s.height,
        AVVideoColorPropertiesKey: [AVVideoColorPrimariesKey: AVVideoColorPrimaries_ITU_R_709_2,
            AVVideoTransferFunctionKey: AVVideoTransferFunction_ITU_R_709_2,
            AVVideoYCbCrMatrixKey: AVVideoYCbCrMatrix_ITU_R_709_2],
        AVVideoCompressionPropertiesKey: [AVVideoAverageBitRateKey: rate,
            AVVideoExpectedSourceFrameRateKey: s.rate, AVVideoAllowFrameReorderingKey: false,
            AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
            AVVideoMaxKeyFrameIntervalKey: max(1,Int(s.rate.rounded()))]
    ]
    try check(writer.canApply(outputSettings: settings, forMediaType: .video), "H.264 unavailable")
    let video = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
    video.mediaTimeScale = CMTimeScale(s.fps[0])
    video.expectsMediaDataInRealTime = false
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: video, sourcePixelBufferAttributes: [
        kCVPixelBufferPixelFormatTypeKey as String: pixels, kCVPixelBufferWidthKey as String: s.width,
        kCVPixelBufferHeightKey as String: s.height, kCVPixelBufferCGImageCompatibilityKey as String: true,
        kCVPixelBufferCGBitmapContextCompatibilityKey as String: true,
        kCVPixelBufferIOSurfacePropertiesKey as String: [:] as [String:Any]
    ])
    try check(writer.canAdd(video), "cannot create video stream")
    writer.add(video)
    var sound: AVAssetWriterInput?
    var source: (AVAssetReader,AVAssetReaderTrackOutput)?
    if let wav {
        let spec: [String:Any] = [AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 48000,
            AVNumberOfChannelsKey: 2, AVEncoderBitRateKey: 192000]
        try check(writer.canApply(outputSettings: spec, forMediaType: .audio), "AAC unavailable")
        let input = AVAssetWriterInput(mediaType: .audio, outputSettings: spec)
        input.expectsMediaDataInRealTime = false
        try check(writer.canAdd(input), "cannot create audio stream")
        writer.add(input)
        sound = input
        source = try readerFor(AVURLAsset(url: wav), .audio, pcm)
    }
    try check(writer.startWriting(), writer.error?.localizedDescription ?? "cannot start writer")
    writer.startSession(atSourceTime: .zero)
    var index = 0, count = 0, lastProgress = Date()
    var reference: [Int:[Double]] = [:]
    while index < s.frames || sound != nil {
        var progress = false
        try check(writer.status == .writing, writer.error?.localizedDescription ?? "invalid writer state")
        if let audio = sound, let (reader, output) = source, audio.isReadyForMoreMediaData {
            if let data = output.copyNextSampleBuffer() {
                try check(audio.append(data), writer.error?.localizedDescription ?? "cannot append audio")
                count += CMSampleBufferGetNumSamples(data)
            } else {
                try check(reader.status == .completed, reader.error?.localizedDescription ?? "truncated PCM")
                audio.markAsFinished()
                sound = nil
            }
            progress = true
        }
        if index < s.frames && video.isReadyForMoreMediaData {
            let proof = try autoreleasepool { try append(s, index, dir, adaptor) }
            if !proof.isEmpty { reference[index] = proof }
            index += 1
            if index == s.frames { video.markAsFinished() }
            progress = true
        }
        if progress { lastProgress = Date() }
        else {
            try check(Date().timeIntervalSince(lastProgress) < 90, "encoder stalled")
            Thread.sleep(forTimeInterval: 0.002)
        }
    }
    try check(count == s.samples, "incorrect PCM duration")
    writer.endSession(atSourceTime: s.stamp(s.frames))
    let ended = DispatchSemaphore(value: 0)
    writer.finishWriting { ended.signal() }
    try check(ended.wait(timeout: .now()+180) == .success, "muxer stalled")
    try check(writer.status == .completed, writer.error?.localizedDescription ?? "MP4 mux failed")
    return reference
}

func verify(_ s: Settings, _ refs: [Int:[Double]]) throws -> [String:Any] {
    let asset = AVURLAsset(url: destination, options: [AVURLAssetPreferPreciseDurationAndTimingKey:true])
    let (reader,output) = try readerFor(asset,.video,[kCVPixelBufferPixelFormatTypeKey as String:pixels])
    var frames = 0, colorError = 0.0, maxTimeError = 0.0
    var gridChecks = [[String: Any]]()
    func next() throws -> Bool {
        guard let sample = output.copyNextSampleBuffer() else { return false }
        let delta = abs(CMSampleBufferGetPresentationTimeStamp(sample).seconds-s.stamp(frames).seconds)
        maxTimeError = max(maxTimeError,delta)
        let image = try need(CMSampleBufferGetImageBuffer(sample), "undecodable frame")
        try check(CVPixelBufferGetWidth(image) == s.width && CVPixelBufferGetHeight(image) == s.height,
                  "decoded extent differs")
        if let original = refs[frames] {
            CVPixelBufferLockBaseAddress(image,.readOnly)
            let proof = signature(image)
            CVPixelBufferUnlockBaseAddress(image,.readOnly)
            let mean = zip(original,proof).reduce(0.0) { $0 + abs($1.0-$1.1) } / Double(original.count)
            colorError = max(colorError, mean)
            gridChecks.append(["frame": frames+s.start, "meanAbsolute8": mean])
        }
        frames += 1
        return true
    }
    while try autoreleasepool(invoking: next) {}
    try check(gridChecks.count == min(12, s.frames), "incomplete color check")
    try check(reader.status == .completed && frames == s.frames, "decoded frame count differs")
    try check(maxTimeError <= 1.0/48000, "decoded timestamps differ")
    try check(colorError < 12, "decoded color check failed, mean 8-bit grid error \(colorError)")
    var report: [String:Any] = [
        "ok": true, "adapter": "avfoundation", "format": "mp4", "video": "H.264",
        "colors": "BT.709 primaries, transfer and matrix, converted from sRGB",
        "width": s.width, "height": s.height, "decoded": frames,
        "maxFrameErrorSeconds": maxTimeError, "maxGridError8": colorError, "gridChecks": gridChecks, "seconds": asset.duration.seconds
    ]
    if s.audio {
        let (audio, stream) = try readerFor(asset,.audio,pcm)
        let path = destination.deletingLastPathComponent().appendingPathComponent("decoded.raw")
        try check(FileManager.default.createFile(atPath: path.path, contents: nil), "cannot create PCM verification file")
        let wave = try FileHandle(forWritingTo: path)
        defer { wave.closeFile() }
        var samples = 0, first: Double?, last = 0.0
        while let chunk = stream.copyNextSampleBuffer() {
            let pts = CMSampleBufferGetPresentationTimeStamp(chunk).seconds
            let n = CMSampleBufferGetNumSamples(chunk)
            let buffer = try need(CMSampleBufferGetDataBuffer(chunk), "missing decoded PCM buffer")
            var bytes = Data(count: 4*n)
            let result = bytes.withUnsafeMutableBytes { (target: UnsafeMutableRawBufferPointer) in
                CMBlockBufferCopyDataBytes(buffer, atOffset: 0, dataLength: 4*n, destination: target.baseAddress!)
            }
            try check(result == kCMBlockBufferNoErr, "could not extract decoded PCM")
            wave.write(bytes)
            if first == nil { first = pts }
            last = pts+Double(n)/48000.0
            samples += n
        }
        try check(audio.status == .completed, audio.error?.localizedDescription ?? "AAC decode failed")
        let start = try need(first, "no audio samples decoded")
        let tolerance = 1.0/s.rate
        try check(abs(start)<=tolerance && abs(last-Double(s.samples)/48000.0)<=tolerance, "decoded audio drift")
        report["audio"] = "AAC"
        report["decodedStartSeconds"] = start
        report["decodedEndSeconds"] = last
        report["delayCompensation"] = "AVAssetReader applies MP4 edit lists"
        report["samples"] = samples
        report["channels"] = 2
        report["sampleRate"] = 48000
    }
    return report
}

do {
    let settings = try JSONDecoder().decode(Settings.self, from: FileHandle.standardInput.readDataToEndOfFile())
    let paths = CommandLine.arguments.dropFirst().map { URL(fileURLWithPath:$0) }
    try check(paths.count == (settings.audio ? 2 : 1), "expected a PNG directory and optionally a WAV")
    let references = try encode(settings,paths[0],settings.audio ? paths[1] : nil)
    let verified = try verify(settings,references)
    FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject: verified))
} catch {
    FileHandle.standardError.write(Data("\(error)\n".utf8))
    exit(1)
}
