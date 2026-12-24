// Makes the small video and picture tests/media.test.js compresses: moving shapes with grain, two
// sound tracks in two languages, a title, a turned picture.
import AVFoundation
import ImageIO
import UniformTypeIdentifiers

let dir = URL(fileURLWithPath: CommandLine.arguments[1])
let (w, h, fps, frames) = (640, 360, 30, 90)

func grain(_ base: UnsafeMutablePointer<UInt8>, _ stride: Int, _ t: Int) {
  var seed = UInt32(t * 7919 + 1)
  for y in 0..<h { for x in 0..<w {
    seed = seed &* 1664525 &+ 1013904223
    let shape = ((x + t * 4) / 40 + y / 40) % 2 * 90, noise = Int(seed >> 28), p = y * stride + x * 4
    base[p] = UInt8(40 + shape + noise); base[p + 1] = UInt8(60 + x * 100 / w + noise); base[p + 2] = UInt8(50 + y * 120 / h + noise); base[p + 3] = 255
  } }
}

let writer = try AVAssetWriter(outputURL: dir.appendingPathComponent("clip.mov"), fileType: .mov)
let title = AVMutableMetadataItem()
title.identifier = .quickTimeMetadataTitle
title.value = "Test clip" as NSString
writer.metadata = [title]
let video = AVAssetWriterInput(mediaType: .video, outputSettings: [AVVideoCodecKey: AVVideoCodecType.jpeg, AVVideoWidthKey: w, AVVideoHeightKey: h])
video.transform = CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: CGFloat(h), ty: 0)
let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: video, sourcePixelBufferAttributes: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA, kCVPixelBufferWidthKey as String: w, kCVPixelBufferHeightKey as String: h])
writer.add(video)
var asbd = AudioStreamBasicDescription(mSampleRate: 48000, mFormatID: kAudioFormatLinearPCM, mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked, mBytesPerPacket: 2, mFramesPerPacket: 1, mBytesPerFrame: 2, mChannelsPerFrame: 1, mBitsPerChannel: 16, mReserved: 0)
var format: CMAudioFormatDescription?
CMAudioFormatDescriptionCreate(allocator: nil, asbd: &asbd, layoutSize: 0, layout: nil, magicCookieSize: 0, magicCookie: nil, extensions: nil, formatDescriptionOut: &format)
let sounds = ["eng", "fra"].map { lang -> AVAssetWriterInput in
  let i = AVAssetWriterInput(mediaType: .audio, outputSettings: nil, sourceFormatHint: format)
  i.languageCode = lang
  writer.add(i)
  return i
}
writer.add(AVAssetWriterInputGroup(inputs: sounds, defaultInput: sounds[0]))
guard writer.startWriting() else { fatalError("\(writer.error!)") }
writer.startSession(atSourceTime: .zero)
func ready(_ i: AVAssetWriterInput) { while !i.isReadyForMoreMediaData { usleep(1000) } }
// each input on its own thread: the writer holds one back until the others catch up
let inputs = DispatchGroup()
DispatchQueue.global().async(group: inputs) {
  for t in 0..<frames {
    ready(video)
    var px: CVPixelBuffer?
    CVPixelBufferPoolCreatePixelBuffer(nil, adaptor.pixelBufferPool!, &px)
    CVPixelBufferLockBaseAddress(px!, [])
    grain(CVPixelBufferGetBaseAddress(px!)!.assumingMemoryBound(to: UInt8.self), CVPixelBufferGetBytesPerRow(px!), t)
    CVPixelBufferUnlockBaseAddress(px!, [])
    adaptor.append(px!, withPresentationTime: CMTime(value: CMTimeValue(t), timescale: CMTimeScale(fps)))
  }
  video.markAsFinished()
}
for (n, s) in sounds.enumerated() {
  DispatchQueue.global().async(group: inputs) {
    let count = 48000 / fps
    for t in 0..<frames {
      let pcm = (0..<count).map { Int16(sin(Double(t * count + $0) * (n == 0 ? 0.05 : 0.09)) * 8000) }
      var block: CMBlockBuffer?, sample: CMSampleBuffer?
      CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil, blockLength: count * 2, blockAllocator: nil, customBlockSource: nil, offsetToData: 0, dataLength: count * 2, flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block)
      _ = pcm.withUnsafeBytes { CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block!, offsetIntoDestination: 0, dataLength: count * 2) }
      CMAudioSampleBufferCreateReadyWithPacketDescriptions(allocator: nil, dataBuffer: block!, formatDescription: format!, sampleCount: count, presentationTimeStamp: CMTime(value: CMTimeValue(t * count), timescale: 48000), packetDescriptions: nil, sampleBufferOut: &sample)
      ready(s)
      s.append(sample!)
    }
    s.markAsFinished()
  }
}
inputs.wait()
let done = DispatchSemaphore(value: 0)
writer.finishWriting { done.signal() }
done.wait()
guard writer.status == .completed else { fatalError("\(writer.error!)") }

// the same clip with sound that goes on after the picture, and with a picture that starts late
let clip = AVURLAsset(url: dir.appendingPathComponent("clip.mov"))
for (name, from) in [("sound-longer", 0.0), ("picture-late", 1.5)] {
  let mix = AVMutableComposition(), whole = CMTimeRange(start: .zero, duration: CMTime(seconds: 3, preferredTimescale: 600))
  let (v, a) = (try await clip.loadTracks(withMediaType: .video)[0], try await clip.loadTracks(withMediaType: .audio)[0])
  try mix.addMutableTrack(withMediaType: .video, preferredTrackID: 0)!.insertTimeRange(whole, of: v, at: CMTime(seconds: from, preferredTimescale: 600))
  let sound = mix.addMutableTrack(withMediaType: .audio, preferredTrackID: 0)!
  try sound.insertTimeRange(whole, of: a, at: .zero)
  try sound.insertTimeRange(whole, of: a, at: whole.end)
  let out = AVAssetExportSession(asset: mix, presetName: AVAssetExportPresetPassthrough)!
  out.outputURL = dir.appendingPathComponent(name + ".mov"); out.outputFileType = .mov
  await out.export()
  guard out.status == .completed else { fatalError("\(name): \(out.error!)") }
}

let space = CGColorSpace(name: CGColorSpace.displayP3)!
let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
grain(ctx.data!.assumingMemoryBound(to: UInt8.self), w * 4, 3)
let to = CGImageDestinationCreateWithURL(dir.appendingPathComponent("photo.jpg") as CFURL, UTType.jpeg.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(to, ctx.makeImage()!, [kCGImageDestinationLossyCompressionQuality: 1.0, kCGImagePropertyOrientation: 6,
  kCGImagePropertyGPSDictionary: [kCGImagePropertyGPSLatitude: 12.5, kCGImagePropertyGPSLatitudeRef: "N", kCGImagePropertyGPSLongitude: 45.25, kCGImagePropertyGPSLongitudeRef: "E"],
  kCGImagePropertyExifDictionary: [kCGImagePropertyExifDateTimeOriginal: "2020:01:02 03:04:05"]] as CFDictionary)
guard CGImageDestinationFinalize(to) else { fatalError("photo") }
