// hunt-media: reads and compresses media with what macOS ships (AVFoundation, VideoToolbox, ImageIO).
// A process of its own, so a file that upsets a decoder never takes Hunt with it, and a cancel is a kill.
//
//   hunt-media probe <file>                         what it is, and why it can't be compressed if it can't
//   hunt-media try <file> <preset> <dir>            compresses a sample: the size to expect, and
//                                                   before.jpg and after.jpg in <dir>
//   hunt-media compress <in> <out> <preset>         a line of {"progress"} as it goes, then {"done"}
//   hunt-media check <before> <after>               the two show the same pictures, and frames to compare
//   hunt-media finish <in> <out>                    dates, tags and permissions of <in> onto <out>
//   hunt-media run <out> <program> <args...>        runs a program, and stops it if Hunt goes away
//
// Prints one JSON object per line. Build: swiftc -O native/hunt-media.swift -o native/hunt-media
import AVFoundation
import Foundation
import ImageIO
import UniformTypeIdentifiers
import VideoToolbox

typealias JSON = [String: Any]
let printing = NSLock()
func emit(_ v: JSON) {
  let d = try! JSONSerialization.data(withJSONObject: v)
  printing.lock(); defer { printing.unlock() }
  // nobody reads this any more: Hunt is gone
  if (d + [10]).withUnsafeBytes({ write(1, $0.baseAddress, $0.count) }) < 0 { quit() }
}
struct Refusal: Error, CustomStringConvertible { let description: String; init(_ s: String) { description = s } }
func fail(_ e: Error) -> Never {
  let n = e as NSError
  let full = n.code == AVError.diskFull.rawValue && n.domain == AVFoundationErrorDomain || (n.userInfo[NSUnderlyingErrorKey] as? NSError)?.code == Int(ENOSPC)
  emit(["error": full ? "The disk filled up. Free some space and try again" : (e as? Refusal)?.description ?? n.localizedDescription])
  exit(1)
}

// ── presets ──
/// Constant quality like HandBrake's VideoToolbox presets (60 at 1080p, 55 at 4K), 0 to 1 here
struct Preset {
  let quality: Double, maxSide: Int?, share: Bool, image: Double, imageSide: Int?, audio: Int?
  static let all: [String: Preset] = [
    "same": Preset(quality: 0.62, maxSide: nil, share: false, image: 0.82, imageSide: nil, audio: nil),
    "smaller": Preset(quality: 0.55, maxSide: nil, share: false, image: 0.65, imageSide: nil, audio: 256_000),
    "smallest": Preset(quality: 0.45, maxSide: 1920, share: false, image: 0.5, imageSide: 2560, audio: 128_000),
    "share": Preset(quality: 0.55, maxSide: 1920, share: true, image: 0.75, imageSide: 2048, audio: 192_000),
  ]
}

// ── what a video holds ──
struct Video {
  let asset: AVURLAsset, track: AVAssetTrack, desc: CMFormatDescription
  let size: CGSize, shown: CGSize, transform: CGAffineTransform, fps: Float, bytes: Int64, duration: CMTime
  /// when there is a picture: sound can start before it, outlast it or go on through a gap
  let seen: [CMTimeRange]
  var span: CMTimeRange { seen.dropFirst().reduce(seen[0]) { $0.union($1) } }
  /// a moment with a picture, `k` of the way through them
  func moment(_ k: Double) -> CMTime {
    var left = seen.reduce(0) { $0 + $1.duration.seconds } * k
    for r in seen { if left < r.duration.seconds { return r.start + CMTime(seconds: left, preferredTimescale: 600) }; left -= r.duration.seconds }
    return seen[0].start
  }
  let audio: [AVAssetTrack], rest: [AVAssetTrack]
  var transfer: String? { ext(kCMFormatDescriptionExtension_TransferFunction) as? String }
  var hdr: String? {
    transfer == kCMFormatDescriptionTransferFunction_ITU_R_2100_HLG as String ? "HLG" : transfer == kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ as String ? "HDR10" : nil
  }
  var atoms: [String: Any] { ext(kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms) as? [String: Any] ?? [:] }
  var dolby: Bool { atoms["dvcC"] != nil || atoms["dvvC"] != nil }
  /// H.264 made of fields. The file rarely says so, so this reads frame_mbs_only_flag from the
  /// stream's own header (ITU-T H.264, 7.3.2.1.1)
  var h264Fields: Bool {
    guard CMFormatDescriptionGetMediaSubType(desc) == kCMVideoCodecType_H264 else { return false }
    var at: UnsafePointer<UInt8>?, count = 0
    guard CMVideoFormatDescriptionGetH264ParameterSetAtIndex(desc, parameterSetIndex: 0, parameterSetPointerOut: &at, parameterSetSizeOut: &count, parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil) == noErr, let at, count > 4 else { return false }
    var sps: [UInt8] = [], zeros = 0
    for b in UnsafeBufferPointer(start: at, count: count) {
      if zeros >= 2 && b == 3 { zeros = 0; continue }
      zeros = b == 0 ? zeros + 1 : 0
      sps.append(b)
    }
    var pos = 32 // past the NAL header, profile, constraints and level
    func bit() -> Int { defer { pos += 1 }; return pos / 8 < sps.count ? Int(sps[pos / 8] >> (7 - pos % 8)) & 1 : 1 }
    func ue() -> Int { var n = 0; while bit() == 0 { n += 1 }; return (0..<n).reduce(1) { v, _ in v << 1 | bit() } - 1 }
    func se() -> Int { let k = ue(); return k % 2 == 0 ? -(k / 2) : k / 2 + 1 }
    _ = ue()
    if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138].contains(sps[1]) {
      let chroma = ue()
      if chroma == 3 { _ = bit() }
      _ = ue(); _ = ue(); _ = bit()
      if bit() == 1 {
        for i in 0..<(chroma == 3 ? 12 : 8) where bit() == 1 {
          var last = 8, next = 8
          for _ in 0..<(i < 6 ? 16 : 64) { if next != 0 { next = (last + se() + 256) % 256 }; last = next == 0 ? last : next }
        }
      }
    }
    _ = ue()
    switch ue() {
    case 0: _ = ue()
    case 1: _ = bit(); _ = se(); _ = se(); for _ in 0..<min(ue(), 255) { _ = se() }
    default: break
    }
    _ = ue(); _ = bit(); _ = ue(); _ = ue()
    return bit() == 0
  }
  func ext(_ k: CFString) -> Any? { CMFormatDescriptionGetExtension(desc, extensionKey: k) }

  init(_ url: URL) async throws {
    asset = AVURLAsset(url: url, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])
    let (tracks, dur, locked) = try await asset.load(.tracks, .duration, .hasProtectedContent)
    if locked { throw Refusal("It's copy-protected") }
    let videos = tracks.filter { $0.mediaType == .video }
    guard let v = videos.first else { throw Refusal("There's no picture in it") }
    if videos.count > 1 { throw Refusal("It has \(videos.count) video tracks, and Hunt would keep only one") }
    let (descs, natural, t, rate, n, when) = try await v.load(.formatDescriptions, .naturalSize, .preferredTransform, .nominalFrameRate, .totalSampleDataLength, .segments)
    guard let d = descs.first else { throw Refusal("macOS can't read this video") }
    if descs.count > 1 { throw Refusal("Its picture format changes partway through") }
    let px = CMVideoFormatDescriptionGetDimensions(d) // as stored: anamorphic video shows wider than that
    (track, desc, size, shown, transform, fps, bytes, duration) = (v, d, CGSize(width: Int(px.width), height: Int(px.height)), natural, t, rate, n, dur)
    seen = when.filter { !$0.isEmpty }.map(\.timeMapping.target)
    if seen.isEmpty { throw Refusal("There's no picture in it") }
    audio = tracks.filter { $0.mediaType == .audio }
    rest = tracks.filter { $0.mediaType != .audio && $0.mediaType != .video }
  }

  /// What re-encoding would quietly throw away: left alone instead
  func refusal() -> String? {
    let sub = CMFormatDescriptionGetMediaSubType(desc)
    if ext(kCMFormatDescriptionExtension_ContainsAlphaChannel) as? Bool == true || sub == kCMVideoCodecType_HEVCWithAlpha || sub == kCMVideoCodecType_AppleProRes4444 || sub == kCMVideoCodecType_AppleProRes4444XQ {
      return "It can hold transparency, which compressing would drop"
    }
    if (ext(kCMFormatDescriptionExtension_FieldCount) as? Int ?? 1) > 1 || h264Fields { return "It's interlaced video, which compressing would blur" }
    let stereo = ["ProjectionKind", "ViewPackingKind", "HasLeftStereoEyeView", "HasRightStereoEyeView"].contains { ext($0 as CFString) != nil }
    if stereo || atoms["lhvC"] != nil { return "It's a spatial or 360° video, which compressing would flatten" }
    return nil
  }

  func target(_ p: Preset) -> CGSize {
    let long = max(size.width, size.height)
    let k = p.maxSide.map { min(1, CGFloat($0) / long) } ?? 1
    return CGSize(width: (size.width * k / 2).rounded() * 2, height: (size.height * k / 2).rounded() * 2) // both codecs store even sizes
  }
  /// HDR stays HDR, so a file to share keeps HEVC then
  func h264(_ p: Preset) -> Bool { p.share && hdr == nil }

  func settings(_ p: Preset) -> JSON {
    let to = target(p)
    var c: JSON = [AVVideoQualityKey: p.quality, AVVideoMaxKeyFrameIntervalDurationKey: 5, AVVideoExpectedSourceFrameRateKey: max(1, Int(fps.rounded()))]
    c[AVVideoProfileLevelKey] = h264(p) ? AVVideoProfileLevelH264HighAutoLevel : kVTProfileLevel_HEVC_Main10_AutoLevel as String
    if hdr != nil {
      c[kVTCompressionPropertyKey_HDRMetadataInsertionMode as String] = kVTHDRMetadataInsertionMode_Auto
      for (from, to) in [(kCMFormatDescriptionExtension_MasteringDisplayColorVolume, kVTCompressionPropertyKey_MasteringDisplayColorVolume), (kCMFormatDescriptionExtension_ContentLightLevelInfo, kVTCompressionPropertyKey_ContentLightLevelInfo)] {
        if let v = ext(from) { c[to as String] = v }
      }
    }
    if let par = ext(kCMFormatDescriptionExtension_PixelAspectRatio) as? JSON, let h = par[kCMFormatDescriptionKey_PixelAspectRatioHorizontalSpacing as String], let v = par[kCMFormatDescriptionKey_PixelAspectRatioVerticalSpacing as String], h as? Int != v as? Int {
      c[AVVideoPixelAspectRatioKey] = [AVVideoPixelAspectRatioHorizontalSpacingKey: h, AVVideoPixelAspectRatioVerticalSpacingKey: v]
    }
    var s: JSON = [AVVideoCodecKey: h264(p) ? AVVideoCodecType.h264 : .hevc, AVVideoWidthKey: Int(to.width), AVVideoHeightKey: Int(to.height), AVVideoCompressionPropertiesKey: c]
    if let a = ext(kCMFormatDescriptionExtension_ColorPrimaries), let b = transfer, let m = ext(kCMFormatDescriptionExtension_YCbCrMatrix) {
      s[AVVideoColorPropertiesKey] = [AVVideoColorPrimariesKey: a, AVVideoTransferFunctionKey: b, AVVideoYCbCrMatrixKey: m]
    }
    return s
  }
}

func fourCC(_ c: FourCharCode) -> String { String(bytes: [24, 16, 8, 0].map { UInt8(c >> $0 & 255) }, encoding: .macOSRoman)!.trimmingCharacters(in: .whitespaces) }
func codec(_ c: FourCharCode) -> String {
  switch fourCC(c) {
  case "avc1", "avc3": return "H.264"
  case "hvc1", "hev1", "dvh1", "dvhe": return "HEVC"
  case "apcn", "apch", "apcs", "apco", "ap4h", "ap4x": return "ProRes"
  case "av01": return "AV1"
  case "vp09": return "VP9"
  case "jpeg", "mjpa", "mjpb": return "Motion JPEG"
  case "mp4v": return "MPEG-4"
  case "aac", "mp4a": return "AAC"
  case "alac": return "Apple Lossless"
  case "lpcm", "sowt", "twos", "in24", "fl32": return "PCM"
  case ".mp3": return "MP3"
  case "flac": return "FLAC"
  case let s: return s.uppercased()
  }
}

/// Reads one output until it ends, on its own queue, pausing whenever the writer is full
func pump(_ input: AVAssetWriterInput, _ next: @escaping () -> CMSampleBuffer?, each: @escaping (CMSampleBuffer) -> Void = { _ in }) async {
  await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
    var ended = false
    input.requestMediaDataWhenReady(on: DispatchQueue(label: "pump")) {
      while !ended && input.isReadyForMoreMediaData {
        if let b = next(), input.append(b) { each(b) } else { ended = true; input.markAsFinished(); done.resume() }
      }
    }
  }
}

struct Made { var frames = 0; var lost: [String] = [] }

/// Encodes a video (a stretch of it, picture only, for a sample). Sound, subtitles, chapters and
/// timecode are copied as they are, except sound for sharing
func encode(_ v: Video, to url: URL, _ p: Preset, sample: CMTimeRange? = nil, progress: ((Double) -> Void)? = nil) async throws -> Made {
  let reader = try AVAssetReader(asset: v.asset)
  if let sample { reader.timeRange = sample }
  let type: AVFileType = url.pathExtension.lowercased() == "mov" ? .mov : url.pathExtension.lowercased() == "m4v" ? .m4v : .mp4
  let writer = try AVAssetWriter(outputURL: url, fileType: type)
  let deep: OSType = v.h264(p) ? kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange : kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange
  let out = AVAssetReaderTrackOutput(track: v.track, outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: deep])
  out.alwaysCopiesSampleData = false
  let settings = v.settings(p)
  guard reader.canAdd(out), writer.canApply(outputSettings: settings, forMediaType: .video) else { throw Refusal("This Mac can't encode this video") }
  reader.add(out)
  let input = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
  input.expectsMediaDataInRealTime = false
  input.transform = v.transform
  input.mediaTimeScale = try await v.track.load(.naturalTimeScale)
  writer.add(input)
  var pumps: [(AVAssetWriterInput, () -> CMSampleBuffer?)] = []
  var made = Made(), inputs: [CMPersistentTrackID: AVAssetWriterInput] = [v.track.trackID: input]
  if sample == nil {
    if type == .mov { writer.movieTimeScale = try await v.asset.load(.duration).timescale }
    writer.shouldOptimizeForNetworkUse = type != .mov || p.share
    writer.metadata = try await metadata(v.asset, type)
    for t in v.audio + v.rest {
      let (descs, lang, ext, on, vol) = try await t.load(.formatDescriptions, .languageCode, .extendedLanguageTag, .isEnabled, .preferredVolume)
      let isAudio = t.mediaType == .audio, desc = descs.first
      let encodeSound = isAudio && p.share && desc.map { CMFormatDescriptionGetMediaSubType($0) != kAudioFormatMPEG4AAC } ?? false
      let sound = encodeSound ? aac(desc!, p.audio!) : nil
      if encodeSound && sound == nil { throw Refusal(oddSpeakers + ": try another preset") }
      let o = AVAssetReaderTrackOutput(track: t, outputSettings: encodeSound ? [AVFormatIDKey: kAudioFormatLinearPCM] : nil)
      o.alwaysCopiesSampleData = false
      let i = AVAssetWriterInput(mediaType: t.mediaType, outputSettings: sound, sourceFormatHint: encodeSound ? nil : desc)
      i.languageCode = lang; i.extendedLanguageTag = ext; i.marksOutputTrackAsEnabled = on
      if isAudio { i.preferredVolume = vol }
      guard desc != nil, reader.canAdd(o), writer.canAdd(i) else { made.lost.append(name(t)); continue }
      reader.add(o); writer.add(i)
      inputs[t.trackID] = i
      pumps.append((i, { o.copyNextSampleBuffer() }))
    }
    // which tracks take turns: a player's language menu is made of these
    for g in try await v.asset.load(.trackGroups) {
      let of = g.trackIDs.compactMap { inputs[$0.int32Value] }
      guard of.count > 1 else { continue }
      let group = AVAssetWriterInputGroup(inputs: of, defaultInput: of.first(where: \.marksOutputTrackAsEnabled))
      if writer.canAdd(group) { writer.add(group) } else { made.lost.append("the language menu") }
    }
    // which track is whose chapters, timecode or subtitles' fallback
    for t in [v.track] + v.audio + v.rest {
      for kind in try await t.load(.availableTrackAssociationTypes) {
        for other in try await t.loadAssociatedTracks(ofType: kind) {
          if let a = inputs[t.trackID], let b = inputs[other.trackID], a.canAddTrackAssociation(withTrackOf: b, type: kind.rawValue) { a.addTrackAssociation(withTrackOf: b, type: kind.rawValue) }
        }
      }
    }
  }
  guard reader.startReading() else { throw reader.error ?? Refusal("macOS can't read this video") }
  guard writer.startWriting() else { throw writer.error ?? Refusal("Couldn't start the new file") }
  let start = sample?.start ?? .zero
  writer.startSession(atSourceTime: start)
  let total = max(0.001, (sample?.duration ?? v.duration).seconds)
  var frames = 0, last = Date.distantPast
  await withTaskGroup(of: Void.self) { g in
    g.addTask {
      await pump(input, { out.copyNextSampleBuffer() }) { b in
        frames += CMSampleBufferGetNumSamples(b)
        if let progress, Date().timeIntervalSince(last) > 0.25 { last = Date(); progress(min(1, (CMSampleBufferGetPresentationTimeStamp(b) - start).seconds / total)) }
      }
    }
    for (i, next) in pumps { g.addTask { await pump(i, next) } }
  }
  if reader.status == .failed { writer.cancelWriting(); throw reader.error ?? Refusal("Reading it stopped partway") }
  if writer.status == .failed { throw writer.error ?? Refusal("Writing the new file failed") }
  await writer.finishWriting()
  guard writer.status == .completed else { throw writer.error ?? Refusal("Writing the new file failed") }
  made.frames = frames
  return made
}

func name(_ t: AVAssetTrack) -> String {
  switch t.mediaType { case .audio: "a sound track"; case .subtitle, .text, .closedCaption: "a subtitle or chapter track"; case .timecode: "the timecode"; default: "a data track" }
}

func aac(_ d: CMFormatDescription, _ stereo: Int) -> JSON? {
  let a = CMAudioFormatDescriptionGetStreamBasicDescription(d)!.pointee
  let ch = Int(a.mChannelsPerFrame)
  // AAC takes up to 320 kbps for two channels and less at low sample rates
  let rate = min(48_000, a.mSampleRate)
  var s: JSON = [AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: rate, AVNumberOfChannelsKey: ch, AVEncoderBitRateKey: min(Int(rate * 3 * Double(ch)), stereo * max(1, ch) / 2)]
  return layout(d, &s) ? s : nil
}
/// Which speakers a layout names, as one set: "side" and "back" surrounds are the same pair unless
/// there are both
func speakers(_ l: UnsafePointer<AudioChannelLayout>, _ size: Int) -> Set<UInt32>? {
  let tag = l.pointee.mChannelLayoutTag
  var full = Data(bytes: l, count: size)
  if tag != kAudioChannelLayoutTag_UseChannelDescriptions {
    var ask: UInt32 = tag == kAudioChannelLayoutTag_UseChannelBitmap ? l.pointee.mChannelBitmap.rawValue : tag, n: UInt32 = 0
    let id = tag == kAudioChannelLayoutTag_UseChannelBitmap ? kAudioFormatProperty_ChannelLayoutForBitmap : kAudioFormatProperty_ChannelLayoutForTag
    guard AudioFormatGetPropertyInfo(id, 4, &ask, &n) == noErr, n > 0 else { return nil }
    full = Data(count: Int(n))
    guard full.withUnsafeMutableBytes({ AudioFormatGetProperty(id, 4, &ask, &n, $0.baseAddress) }) == noErr else { return nil }
  }
  let labels: [UInt32] = full.withUnsafeBytes { b in
    let at = MemoryLayout<AudioChannelLayout>.offset(of: \.mChannelDescriptions)!, step = MemoryLayout<AudioChannelDescription>.stride
    let n = Int(b.loadUnaligned(fromByteOffset: 8, as: UInt32.self))
    return at + n * step <= b.count ? (0..<n).map { b.loadUnaligned(fromByteOffset: at + $0 * step, as: UInt32.self) } : []
  }
  let back = [kAudioChannelLabel_RearSurroundLeft: kAudioChannelLabel_LeftSurround, kAudioChannelLabel_RearSurroundRight: kAudioChannelLabel_RightSurround]
  return Set(labels.map { x in back[x].flatMap { labels.contains($0) ? nil : $0 } ?? x })
}
/// More than two channels need a layout MPEG-4 knows, with the very same speakers. False without one
func layout(_ d: CMFormatDescription, _ s: inout JSON) -> Bool {
  let ch = s[AVNumberOfChannelsKey] as? Int ?? 0
  if ch <= 2 { return true }
  // only what was measured to keep every channel: Apple's encoders take quad, 7.1 and (as AAC) 4.0
  // too, then leave the last pair silent
  let lossless = s[AVFormatIDKey] as? AudioFormatID == kAudioFormatAppleLossless
  let tags: [Int: AudioChannelLayoutTag] = [3: kAudioChannelLayoutTag_AAC_3_0, 5: kAudioChannelLayoutTag_AAC_5_0, 6: kAudioChannelLayoutTag_AAC_5_1, 7: kAudioChannelLayoutTag_AAC_6_1]
  guard let tag = ch == 4 && lossless ? kAudioChannelLayoutTag_AAC_4_0 : tags[ch] else { return false }
  var size = 0
  guard let from = CMAudioFormatDescriptionGetChannelLayout(d, sizeOut: &size), let want = speakers(from, size), want.count == ch else { return false }
  var l = AudioChannelLayout(); l.mChannelLayoutTag = tag
  let n = MemoryLayout<AudioChannelLayout>.size
  guard speakers(&l, n) == want else { return false }
  s[AVChannelLayoutKey] = Data(bytes: &l, count: n)
  return true
}
let oddSpeakers = "Its sound is laid out for speakers macOS can't compress without losing some"

/// The file's own metadata, and the day it was filmed when only the container's header says it
func metadata(_ a: AVAsset, _ type: AVFileType) async throws -> [AVMetadataItem] {
  var items: [AVMetadataItem] = []
  for f in try await a.load(.availableMetadataFormats) { items += try await a.loadMetadata(for: f) }
  // sound files tag in ID3, Vorbis or WAV terms, which an MPEG-4 file can't hold (one of them makes
  // the writer drop them all): carried by what they mean
  if type == .m4a || type == .mp4 {
    let names: [String: AVMetadataIdentifier] = ["title": .iTunesMetadataSongName, "artist": .iTunesMetadataArtist, "creator": .iTunesMetadataArtist, "albumName": .iTunesMetadataAlbum, "album": .iTunesMetadataAlbum, "artwork": .iTunesMetadataCoverArt,
      "creationDate": .iTunesMetadataReleaseDate, "date": .iTunesMetadataReleaseDate, "year": .iTunesMetadataReleaseDate, "type": .iTunesMetadataUserGenre, "genre": .iTunesMetadataUserGenre, "composer": .iTunesMetadataComposer,
      "description": .iTunesMetadataDescription, "comment": .iTunesMetadataUserComment, "comments": .iTunesMetadataUserComment, "copyrights": .iTunesMetadataCopyright, "copyright": .iTunesMetadataCopyright]
    let all = items
    items = all.filter { [.iTunes, .quickTimeMetadata, .quickTimeUserData, .isoUserData].contains($0.keySpace) }
    for i in all {
      guard ![.iTunes, .quickTimeMetadata].contains(i.keySpace) else { continue }
      let key = i.commonKey?.rawValue ?? (i.key as? String)?.lowercased().replacingOccurrences(of: "info-", with: "")
      guard let key, let id = names[key], !items.contains(where: { $0.identifier == id }), let value = try await i.load(.value) else { continue }
      let m = AVMutableMetadataItem(); m.identifier = id; m.value = value; m.extendedLanguageTag = "und"; items.append(m)
    }
  }
  if type != .m4a, !items.contains(where: { $0.identifier == .quickTimeMetadataCreationDate }), let made = try await a.load(.creationDate), let d = try await made.load(.dateValue) {
    let m = AVMutableMetadataItem(); m.identifier = .quickTimeMetadataCreationDate
    m.value = ISO8601DateFormatter().string(from: d) as NSString; m.dataType = kCMMetadataBaseDataType_UTF8 as String
    items.append(m)
  }
  return items
}

// ── audio files ──
struct Sound {
  let asset: AVURLAsset, track: AVAssetTrack, desc: CMFormatDescription, basic: AudioStreamBasicDescription, duration: CMTime, rate: Float
  var lossless: Bool { basic.mFormatID == kAudioFormatLinearPCM }
  init(_ url: URL) async throws {
    asset = AVURLAsset(url: url, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])
    let (tracks, d, locked) = try await asset.load(.tracks, .duration, .hasProtectedContent)
    if locked { throw Refusal("It's copy-protected") }
    guard tracks.count == 1, let t = tracks.first, t.mediaType == .audio else { throw Refusal(tracks.isEmpty ? "macOS can't read this audio" : "It holds more than one track, such as chapters") }
    let descs = try await t.load(.formatDescriptions)
    guard let f = descs.first, let b = CMAudioFormatDescriptionGetStreamBasicDescription(f)?.pointee else { throw Refusal("macOS can't read this audio") }
    (track, desc, basic, duration, rate) = (t, f, b, d, Float(Double(size(url)) * 8 / max(0.01, d.seconds)))
  }
  func settings(_ p: Preset) -> JSON? {
    if let r = p.audio { return aac(desc, r) }
    var s: JSON = [AVFormatIDKey: kAudioFormatAppleLossless, AVSampleRateKey: basic.mSampleRate, AVNumberOfChannelsKey: Int(basic.mChannelsPerFrame), AVEncoderBitDepthHintKey: basic.mBitsPerChannel <= 16 ? 16 : 24]
    return layout(desc, &s) ? s : nil
  }
  func refusal(_ p: Preset) -> String? {
    if settings(p) == nil { return oddSpeakers }
    if p.audio == nil && lossless && basic.mBitsPerChannel > 24 && basic.mFormatFlags & kAudioFormatFlagIsFloat == 0 { return "It's 32-bit sound, more than macOS's lossless format holds: try Smaller" }
    guard let r = p.audio else { return lossless ? nil : "It's already compressed, so shrinking it more means losing some sound: try Smaller" }
    let now = Int(rate), want = r * max(1, Int(basic.mChannelsPerFrame)) / 2
    return !lossless && now < want * 5 / 4 ? "It's already about \(now / 1000) kbps, so this wouldn't save much" : nil
  }
}
func encodeSound(_ s: Sound, to url: URL, _ p: Preset, sample: CMTimeRange? = nil, progress: ((Double) -> Void)? = nil) async throws {
  let reader = try AVAssetReader(asset: s.asset), writer = try AVAssetWriter(outputURL: url, fileType: .m4a)
  if let sample { reader.timeRange = sample }
  var pcm: JSON = [AVFormatIDKey: kAudioFormatLinearPCM]
  if p.audio == nil { pcm.merge([AVLinearPCMBitDepthKey: s.basic.mBitsPerChannel <= 16 ? 16 : 32, AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false, AVLinearPCMIsNonInterleaved: false]) { a, _ in a } }
  let out = AVAssetReaderTrackOutput(track: s.track, outputSettings: pcm)
  guard let settings = s.settings(p) else { throw Refusal(oddSpeakers) }
  guard reader.canAdd(out), writer.canApply(outputSettings: settings, forMediaType: .audio) else { throw Refusal("macOS can't encode this audio") }
  let input = AVAssetWriterInput(mediaType: .audio, outputSettings: settings)
  reader.add(out); writer.add(input)
  if sample == nil { writer.metadata = try await metadata(s.asset, .m4a) }
  guard reader.startReading(), writer.startWriting() else { throw reader.error ?? writer.error ?? Refusal("macOS can't read this audio") }
  let start = sample?.start ?? .zero, total = max(0.001, (sample?.duration ?? s.duration).seconds)
  writer.startSession(atSourceTime: start)
  var last = Date.distantPast
  await pump(input, { out.copyNextSampleBuffer() }) { b in
    if let progress, Date().timeIntervalSince(last) > 0.25 { last = Date(); progress(min(1, (CMSampleBufferGetPresentationTimeStamp(b) - start).seconds / total)) }
  }
  if reader.status == .failed { writer.cancelWriting(); throw reader.error ?? Refusal("Reading it stopped partway") }
  await writer.finishWriting()
  guard writer.status == .completed else { throw writer.error ?? Refusal("Writing the new file failed") }
}
/// A FLAC's pictures, which macOS doesn't read
func flacCover(_ url: URL) -> Bool {
  guard let f = try? FileHandle(forReadingFrom: url), (try? f.read(upToCount: 4)) == Data("fLaC".utf8) else { return false }
  var at: UInt64 = 4
  for _ in 0..<128 {
    guard (try? f.seek(toOffset: at)) != nil, let h = try? f.read(upToCount: 4), h.count == 4 else { return false }
    if h[0] & 0x7f == 6 { return true }
    if h[0] & 0x80 != 0 { return false }
    at += 4 + (UInt64(h[1]) << 16 | UInt64(h[2]) << 8 | UInt64(h[3]))
  }
  return false
}
/// Markers and broadcast notes in a WAV, which an MPEG-4 file has no place for
func wavNotes(_ url: URL) -> Bool {
  guard let f = try? FileHandle(forReadingFrom: url), let h = try? f.read(upToCount: 12), h.count == 12, h.prefix(4) == Data("RIFF".utf8) || h.prefix(4) == Data("RF64".utf8) else { return false }
  var at: UInt64 = 12
  for _ in 0..<64 {
    guard (try? f.seek(toOffset: at)) != nil, let c = try? f.read(upToCount: 8), c.count == 8 else { return false }
    if ["bext", "cue ", "iXML", "smpl"].contains(String(decoding: c.prefix(4), as: UTF8.self)) { return true }
    let n = c.suffix(4).reversed().reduce(UInt64(0)) { $0 << 8 | UInt64($1) }
    if n == 0xffff_ffff { return false }
    at += 8 + n + n % 2
  }
  return false
}

// ── pictures ──
struct Picture {
  let src: CGImageSource, type: UTType, props: JSON, alpha: Bool, depth: Int, width: Int, height: Int
  init(_ url: URL) throws {
    guard let s = CGImageSourceCreateWithURL(url as CFURL, nil), let id = CGImageSourceGetType(s), let t = UTType(id as String), CGImageSourceGetCount(s) > 0,
      let p = CGImageSourceCopyPropertiesAtIndex(s, CGImageSourceGetPrimaryImageIndex(s), nil) as? JSON, let w = p["PixelWidth"] as? Int, let h = p["PixelHeight"] as? Int
    else { throw Refusal("macOS can't read this picture") }
    (src, type, props, width, height) = (s, t, p, w, h)
    alpha = p[kCGImagePropertyHasAlpha as String] as? Bool ?? false
    depth = p[kCGImagePropertyDepth as String] as? Int ?? 8
  }
  var index: Int { CGImageSourceGetPrimaryImageIndex(src) }
  var profile: String? { props[kCGImagePropertyProfileName as String] as? String }
  var orientation: Int { props[kCGImagePropertyOrientation as String] as? Int ?? 1 }
  var extras: Set<String> {
    Set([kCGImageAuxiliaryDataTypeHDRGainMap, kCGImageAuxiliaryDataTypeDepth, kCGImageAuxiliaryDataTypeDisparity, kCGImageAuxiliaryDataTypePortraitEffectsMatte].filter { CGImageSourceCopyAuxiliaryDataInfoAtIndex(src, index, $0) != nil }.map { $0 as String })
  }
  func refusal() -> String? {
    if type.conforms(to: .rawImage) { return "It's a camera raw file, the original of its photo" }
    if CGImageSourceGetCount(src) > 1 { return type == .gif || type == .png ? "It's an animation" : "It holds \(CGImageSourceGetCount(src)) pictures or pages" }
    if ![UTType.jpeg, .heic, .png, .tiff, .bmp, .heif].contains(type) { return type == .gif ? "GIF has no smaller version of itself" : "Hunt can't write this kind of picture" }
    if depth > 8 && type != .heic { return "It has \(depth) bits per colour, and compressing would drop to 8" }
    if (props[kCGImagePropertyColorModel as String] as? String) == "CMYK" { return "It's in print colours (CMYK)" }
    return nil
  }
  /// JPEG stays JPEG, the rest become HEIC. To share: JPEG, or PNG when something shows through
  func target(_ p: Preset) -> UTType { p.share ? (alpha ? .png : .jpeg) : type == .jpeg ? .jpeg : .heic }
  func encoded(_ p: Preset) throws -> Data {
    let data = NSMutableData()
    guard let d = CGImageDestinationCreateWithData(data, target(p).identifier as CFString, 1, nil) else { throw Refusal("This Mac can't write \(target(p).preferredFilenameExtension ?? "that")") }
    var o: JSON = [kCGImageDestinationLossyCompressionQuality as String: p.image]
    if #available(macOS 14.0, *) { o[kCGImageDestinationPreserveGainMap as String] = true }
    if let m = p.imageSide, max(width, height) > m { o[kCGImageDestinationImageMaxPixelSize as String] = m }
    CGImageDestinationAddImageFromSource(d, src, index, o as CFDictionary)
    guard CGImageDestinationFinalize(d) else { throw Refusal("Writing the new picture failed") }
    return data as Data
  }
  /// What the new picture doesn't have that this one does. Throws when it's not the same picture
  func lost(in data: Data) throws -> [String] {
    guard let s = CGImageSourceCreateWithData(data as CFData, nil), let img = CGImageSourceCreateImageAtIndex(s, 0, nil) else { throw Refusal("The new picture doesn't open") }
    let p = CGImageSourceCopyPropertiesAtIndex(s, 0, nil) as? JSON ?? [:]
    var out: [String] = []
    if abs(Double(img.width) / Double(img.height) - Double(width) / Double(height)) > 0.02 || p[kCGImagePropertyOrientation as String] as? Int ?? 1 != orientation { throw Refusal("The new picture has another shape") }
    if p[kCGImagePropertyDepth as String] as? Int ?? 8 < depth { out.append("10-bit colour") }
    if alpha && p[kCGImagePropertyHasAlpha as String] as? Bool != true { out.append("transparency") }
    if let profile, p[kCGImagePropertyProfileName as String] as? String != profile { out.append("the colour profile") }
    for (key, what) in [(kCGImagePropertyGPSDictionary, "the location"), (kCGImagePropertyExifDictionary, "camera details")] {
      let (a, b) = (props[key as String] as? JSON, p[key as String] as? JSON)
      if let a, a["DateTimeOriginal"] as? String != b?["DateTimeOriginal"] as? String || a["Latitude"] as? Double != nil && b?["Latitude"] as? Double == nil { out.append(what) }
    }
    var aux: Set<String> = []
    for t in extras where CGImageSourceCopyAuxiliaryDataInfoAtIndex(s, 0, t as CFString) != nil { aux.insert(t) }
    if extras.contains(kCGImageAuxiliaryDataTypeHDRGainMap as String) && !aux.contains(kCGImageAuxiliaryDataTypeHDRGainMap as String) { out.append("the HDR highlights") }
    if !extras.subtracting(aux).subtracting([kCGImageAuxiliaryDataTypeHDRGainMap as String]).isEmpty { out.append("the depth used for portrait edits") }
    return out
  }
}

// ── looking ──
func jpeg(_ i: CGImage, _ url: URL) {
  guard let d = CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString, 1, nil) else { return }
  CGImageDestinationAddImage(d, i, [kCGImageDestinationLossyCompressionQuality as String: 0.95] as CFDictionary)
  CGImageDestinationFinalize(d)
}
/// A part of the middle at full size, so what compressing did shows: shrunk whole it never would
func detail(_ i: CGImage, like full: CGSize? = nil) -> CGImage {
  let full = full ?? CGSize(width: i.width, height: i.height)
  let k = CGFloat(i.width) / full.width, w = min(full.width, 1200), h = min(full.height, 750)
  let r = CGRect(x: (full.width - w) / 2 * k, y: (full.height - h) / 2 * k, width: w * k, height: h * k)
  guard let c = i.cropping(to: r.integral) else { return i }
  if k == 1 { return c }
  let ctx = CGContext(data: nil, width: Int(w), height: Int(h), bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
  ctx?.interpolationQuality = .high; ctx?.draw(c, in: CGRect(x: 0, y: 0, width: w, height: h))
  return ctx?.makeImage() ?? c
}
func frame(_ a: AVAsset, _ t: CMTime, side: CGFloat? = nil, exact: Bool = true) async throws -> CGImage {
  let g = AVAssetImageGenerator(asset: a)
  g.appliesPreferredTrackTransform = true
  if exact { g.requestedTimeToleranceBefore = CMTime(value: 1, timescale: 30); g.requestedTimeToleranceAfter = CMTime(value: 1, timescale: 30) }
  if let side { g.maximumSize = CGSize(width: side, height: side) }
  return try await g.image(at: t).image
}
func still(_ s: CGImageSource, _ side: Int) throws -> CGImage {
  guard let i = CGImageSourceCreateThumbnailAtIndex(s, 0, [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceThumbnailMaxPixelSize: side, kCGImageSourceCreateThumbnailWithTransform: true] as CFDictionary) else { throw Refusal("The new picture doesn't open") }
  return i
}
/// How far apart two pictures are, 0 to 255, seen small and in grey: compression barely moves it,
/// a green or torn frame does
func apart(_ a: CGImage, _ b: CGImage) -> Double {
  func grey(_ i: CGImage) -> [UInt8] {
    var px = [UInt8](repeating: 0, count: 48 * 48)
    px.withUnsafeMutableBytes {
      let c = CGContext(data: $0.baseAddress, width: 48, height: 48, bitsPerComponent: 8, bytesPerRow: 48, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0)!
      c.interpolationQuality = .medium; c.draw(i, in: CGRect(x: 0, y: 0, width: 48, height: 48))
    }
    return px
  }
  return zip(grey(a), grey(b)).reduce(0) { $0 + Double(abs(Int($1.0) - Int($1.1))) } / 2304
}
func sameFrames(_ v: Video, _ b: AVAsset) async throws {
  for k in [0.02, 0.5, 0.95] {
    let t = v.moment(k)
    let (x, y) = (try await frame(v.asset, t, side: 320), try await frame(b, t, side: 320))
    let off = apart(x, y)
    if off > 14 { throw Refusal("The new video doesn't look like the original at \(Int(t.seconds)) seconds, so Hunt threw it away") }
  }
}
func size(_ u: URL) -> Int64 { Int64((try? u.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0) }

// ── commands ──
enum File { case video(Video), sound(Sound), picture(Picture) }
func open(_ u: URL) async throws -> File {
  if let t = UTType(filenameExtension: u.pathExtension), t.conforms(to: .image) { return .picture(try Picture(u)) }
  if let t = UTType(filenameExtension: u.pathExtension), t.conforms(to: .audio) { return .sound(try await Sound(u)) }
  return .video(try await Video(u))
}
func options(_ why: (Preset) -> String?, _ warn: (Preset) -> [String], _ ext: (Preset) -> String) -> JSON {
  var o: JSON = [:]
  for (id, p) in Preset.all { o[id] = ["refuse": why(p) as Any? ?? NSNull(), "warn": warn(p), "ext": ext(p)] as JSON }
  return o
}
func movExt(_ u: URL) -> String { ["mp4", "m4v"].contains(u.pathExtension.lowercased()) ? u.pathExtension.lowercased() : "mov" }

func probe(_ u: URL) async throws {
  switch try await open(u) {
  case .video(let v):
    let box = v.shown.applying(v.transform), why = v.refusal()
    var langs: [String] = []
    for t in v.audio { langs.append(try await t.load(.extendedLanguageTag) ?? "") }
    let text = v.rest.filter { [.subtitle, .text, .closedCaption].contains($0.mediaType) }
    let audioCodec = try await v.audio.first?.load(.formatDescriptions).first.map { codec(CMFormatDescriptionGetMediaSubType($0)) }
    emit(["kind": "video", "width": Int(abs(box.width)), "height": Int(abs(box.height)), "duration": v.duration.seconds, "fps": Double(v.fps), "codec": codec(CMFormatDescriptionGetMediaSubType(v.desc)),
      "hdr": v.dolby ? "Dolby Vision" : v.hdr as Any? ?? NSNull(), "audio": v.audio.count, "audioCodec": audioCodec as Any? ?? NSNull(), "subtitles": text.count, "bitrate": Double(v.bytes) * 8 / max(0.01, v.duration.seconds),
      "presets": options({ _ in why }, { p in
        var w: [String] = []
        if v.dolby { w.append("Dolby Vision's scene-by-scene tuning goes; the HDR picture stays") }
        if p.share && !v.h264(p) { w.append("It stays HDR, which older phones and some apps can't play") }
        if v.h264(p) && !v.rest.isEmpty { w.append("Subtitles, chapters or timecode may not fit in a file made to share") }
        if let m = p.maxSide, max(v.size.width, v.size.height) > CGFloat(m) { w.append("The picture shrinks to \(Int(v.target(p).applying(v.transform).width.magnitude)) × \(Int(v.target(p).applying(v.transform).height.magnitude))") }
        return w
      }, { $0.share ? "mp4" : movExt(u) })])
  case .sound(let s):
    let notes = wavNotes(u), float = s.basic.mFormatFlags & kAudioFormatFlagIsFloat != 0 && s.lossless
    emit(["kind": "audio", "duration": s.duration.seconds, "codec": codec(s.basic.mFormatID), "bitrate": Double(s.rate), "channels": Int(s.basic.mChannelsPerFrame), "sampleRate": s.basic.mSampleRate,
      "presets": options(s.refusal, { p in
        var w = notes ? ["Markers and broadcast notes in this WAV don't fit in the new file"] : flacCover(u) ? ["The cover picture isn't carried over"] : []
        if p.audio == nil && float { w.append("32-bit float becomes 24-bit: peaks above full volume are cut") }
        if p.audio != nil && s.basic.mSampleRate > 48_000 { w.append("The sample rate drops to 48 kHz") }
        return w
      }, { _ in "m4a" })])
  case .picture(let p):
    let why = p.refusal(), turned = p.orientation > 4
    emit(["kind": "image", "width": turned ? p.height : p.width, "height": turned ? p.width : p.height, "codec": p.type.preferredFilenameExtension?.uppercased() ?? "Image",
      "hdr": p.extras.contains(kCGImageAuxiliaryDataTypeHDRGainMap as String) ? "HDR" : NSNull(), "presets": options({ _ in why }, { q in
        var w: [String] = []
        if let m = q.imageSide, max(p.width, p.height) > m { w.append("The long side shrinks to \(m) pixels") }
        if p.target(q) != p.type { w.append("The format changes to \(p.target(q) == .heic ? "HEIC" : p.target(q).preferredFilenameExtension!.uppercased())") }
        return w
      }, { p.target($0) == p.type ? u.pathExtension : p.target($0) == .jpeg ? "jpg" : p.target($0).preferredFilenameExtension! })])
  }
}

/// Three short stretches at 20, 50 and 80 percent; a short file whole
func stretches(_ all: CMTimeRange, _ each: Double) -> [CMTimeRange] {
  let d = all.duration
  if d.seconds <= each * 4 { return [all] }
  return [0.2, 0.5, 0.8].map { CMTimeRange(start: all.start + CMTime(seconds: d.seconds * $0, preferredTimescale: 600), duration: CMTime(seconds: each, preferredTimescale: 600)) }
}
func trial(_ u: URL, _ p: Preset, _ dir: URL) async throws {
  let before = dir.appendingPathComponent("before.jpg"), after = dir.appendingPathComponent("after.jpg"), whole = size(u)
  switch try await open(u) {
  case .video(let v):
    if let r = v.refusal() { throw Refusal(r) }
    var was: Int64 = 0, now: Int64 = 0
    for (n, r) in stretches(v.span, 2).enumerated() {
      // what the same stretch takes now: a busy scene counts against a busy scene
      let reader = try AVAssetReader(asset: v.asset), o = AVAssetReaderTrackOutput(track: v.track, outputSettings: nil)
      reader.timeRange = r; reader.add(o); reader.startReading()
      while let b = o.copyNextSampleBuffer() { let t = CMSampleBufferGetPresentationTimeStamp(b); if t >= r.start && t < r.end { was += Int64(CMSampleBufferGetTotalSampleSize(b)) } }
      let part = dir.appendingPathComponent("sample\(n).mov")
      defer { try? FileManager.default.removeItem(at: part) }
      _ = try await encode(v, to: part, p, sample: r)
      let made = AVURLAsset(url: part)
      now += try await made.loadTracks(withMediaType: .video).first?.load(.totalSampleDataLength) ?? 0
      if n == 1 || r == v.span {
        let at = CMTime(seconds: r.duration.seconds / 2, preferredTimescale: 600)
        let x = try await frame(v.asset, r.start + at)
        jpeg(detail(x), before)
        jpeg(detail(try await frame(made, at), like: CGSize(width: x.width, height: x.height)), after)
      }
    }
    guard was > 0 else { throw Refusal("macOS can't read this video") }
    var other = whole - v.bytes
    if p.share { for t in v.audio { // sound that becomes AAC
      let (n, d) = try await t.load(.totalSampleDataLength, .formatDescriptions)
      if let d = d.first, CMFormatDescriptionGetMediaSubType(d) != kAudioFormatMPEG4AAC {
        guard let rate = aac(d, p.audio!)?[AVEncoderBitRateKey] as? Int else { throw Refusal(oddSpeakers + ": try another preset") }
        other += Int64(Double(rate) / 8 * v.duration.seconds) - n
      }
    } }
    emit(["size": max(0, other) + Int64(Double(v.bytes) * Double(now) / Double(was)), "exact": false, "before": before.path, "after": after.path])
  case .sound(let s):
    if let r = s.refusal(p) { throw Refusal(r) }
    var secs = 0.0, now: Int64 = 0
    for r in stretches(CMTimeRange(start: .zero, duration: s.duration), 10) {
      let part = dir.appendingPathComponent("sample.m4a")
      try? FileManager.default.removeItem(at: part)
      defer { try? FileManager.default.removeItem(at: part) }
      try await encodeSound(s, to: part, p, sample: r)
      now += try await AVURLAsset(url: part).loadTracks(withMediaType: .audio).first?.load(.totalSampleDataLength) ?? 0
      secs += r.duration.seconds
    }
    emit(["size": Int64(Double(now) / max(0.01, secs) * s.duration.seconds) + 40_000, "exact": false])
  case .picture(let i):
    if let r = i.refusal() { throw Refusal(r) }
    let data = try i.encoded(p), lost = try i.lost(in: data)
    guard let s = CGImageSourceCreateWithData(data as CFData, nil) else { throw Refusal("The new picture doesn't open") }
    let x = try still(i.src, max(i.width, i.height))
    jpeg(detail(x), before)
    jpeg(detail(try still(s, max(i.width, i.height)), like: CGSize(width: x.width, height: x.height)), after)
    emit(["size": data.count, "exact": true, "lost": lost, "before": before.path, "after": after.path])
  }
}

func compress(_ u: URL, _ to: URL, _ p: Preset) async throws {
  let say: (Double) -> Void = { emit(["progress": $0]) }
  var lost: [String] = []
  switch try await open(u) {
  case .video(let v):
    if let r = v.refusal() { throw Refusal(r) }
    let made = try await encode(v, to: to, p, progress: say)
    emit(["checking": true])
    let n = try await Video(to), want = v.target(p)
    if abs(n.duration.seconds - v.duration.seconds) > max(0.15, 2 / Double(max(1, v.fps))) { throw Refusal("The new video came out \(String(format: "%.1f", n.duration.seconds)) seconds long instead of \(String(format: "%.1f", v.duration.seconds)), so Hunt threw it away") }
    if n.size != want || abs(n.shown.width / n.shown.height - v.shown.width / v.shown.height) > 0.02 || n.transform.a != v.transform.a || n.transform.b != v.transform.b { throw Refusal("The new video has another shape, so Hunt threw it away") }
    let count = AVAssetReaderTrackOutput(track: n.track, outputSettings: nil), r = try AVAssetReader(asset: n.asset)
    r.add(count); r.startReading()
    var frames = 0; while let b = count.copyNextSampleBuffer() { frames += CMSampleBufferGetNumSamples(b) }
    if frames != made.frames || frames == 0 { throw Refusal("The new video is missing frames, so Hunt threw it away") }
    if n.audio.count + made.lost.filter({ $0 == "a sound track" }).count != v.audio.count { throw Refusal("The new video is missing sound, so Hunt threw it away") }
    if let h = v.hdr, n.hdr != h { throw Refusal("The new video lost its HDR, so Hunt threw it away") }
    try await sameFrames(v, n.asset)
    lost = made.lost + (v.dolby && !n.dolby ? ["Dolby Vision's scene-by-scene tuning"] : [])
  case .sound(let s):
    if let r = s.refusal(p) { throw Refusal(r) }
    try await encodeSound(s, to: to, p, progress: say)
    emit(["checking": true])
    let n = try await Sound(to)
    if abs(n.duration.seconds - s.duration.seconds) > 0.15 || n.basic.mChannelsPerFrame != s.basic.mChannelsPerFrame { throw Refusal("The new file isn't the same length or lost a channel, so Hunt threw it away") }
    if wavNotes(u) { lost = ["markers and broadcast notes"] }
    if flacCover(u) { lost = ["the cover picture"] }
  case .picture(let i):
    if let r = i.refusal() { throw Refusal(r) }
    let data = try i.encoded(p)
    lost = try i.lost(in: data)
    guard let s = CGImageSourceCreateWithData(data as CFData, nil), apart(try still(i.src, 320), try still(s, 320)) <= 14 else { throw Refusal("The new picture doesn't look like the original, so Hunt threw it away") }
    try data.write(to: to, options: .withoutOverwriting)
  }
  lost += try finish(u, to)
  emit(["done": true, "size": size(to), "lost": lost])
}

/// Two finished files side by side, for the compare view
func check(_ a: URL, _ b: URL, _ dir: URL?) async throws {
  if UTType(filenameExtension: a.pathExtension)?.conforms(to: .image) == true {
    guard let x = CGImageSourceCreateWithURL(a as CFURL, nil), let y = CGImageSourceCreateWithURL(b as CFURL, nil) else { throw Refusal("macOS can't read this picture") }
    let (i, j) = (try still(x, 20_000), try still(y, 20_000))
    if apart(i, j) > 14 { throw Refusal("They aren't the same picture") }
    if let dir { jpeg(detail(i), dir.appendingPathComponent("before.jpg")); jpeg(detail(j, like: CGSize(width: i.width, height: i.height)), dir.appendingPathComponent("after.jpg")) }
  }
  emit(["done": true])
}

/// The original's dates, Finder tags, comments and permissions
func finish(_ from: URL, _ to: URL) throws -> [String] {
  // a private file must not become one others can read
  if copyfile(from.path, to.path, nil, copyfile_flags_t(COPYFILE_SECURITY)) != 0 { throw Refusal("Couldn't copy the original's permissions, so Hunt threw the new file away") }
  let tags = copyfile(from.path, to.path, nil, copyfile_flags_t(COPYFILE_XATTR)) == 0
  if let a = try? FileManager.default.attributesOfItem(atPath: from.path) {
    try? FileManager.default.setAttributes(a.filter { [.creationDate, .modificationDate].contains($0.key) }, ofItemAtPath: to.path)
  }
  return tags ? [] : ["Finder tags and comments"]
}

/// The unfinished file, and the one macOS's writer keeps beside it (name.sb-…)
func sweep(_ out: String) {
  let u = URL(fileURLWithPath: out), dir = u.deletingLastPathComponent()
  for n in (try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? [] where n == u.lastPathComponent || n.hasPrefix(u.lastPathComponent + ".sb-") { unlink(dir.appendingPathComponent(n).path) }
}
/// Hunt quit or crashed: stop, and leave no half file
var unfinished: String?
func quit() -> Never { if child > 0 { kill(child, SIGKILL) }; if let unfinished { sweep(unfinished) }; exit(3) }
var child: pid_t = 0
func followParent(_ out: String?) {
  unfinished = out
  signal(SIGPIPE, SIG_IGN)
  let parent = getppid()
  let t = DispatchSource.makeTimerSource(queue: .global())
  t.schedule(deadline: .now() + 1, repeating: 1)
  t.setEventHandler { if getppid() != parent { quit() } }
  t.resume()
  withExtendedLifetime(t) { _ = Unmanaged.passRetained(t as AnyObject) }
}

let args = CommandLine.arguments
func url(_ i: Int) -> URL { URL(fileURLWithPath: args[i]) }
func preset(_ i: Int) throws -> Preset { guard let p = Preset.all[args[i]] else { throw Refusal("Unknown preset") }; return p }
do {
  guard args.count > 2 else { throw Refusal("usage: hunt-media probe|try|compress|check|finish|run <file> ...") }
  switch (args[1], args.count) {
  case ("probe", 3): followParent(nil); try await probe(url(2))
  case ("try", 5): followParent(nil); try await trial(url(2), preset(3), url(4))
  case ("compress", 5): followParent(args[3]); try await compress(url(2), url(3), preset(4))
  case ("check", 4...5): followParent(nil); try await check(url(2), url(3), args.count == 5 ? url(4) : nil)
  case ("finish", 4): emit(["done": true, "lost": try finish(url(2), url(3))])
  case ("run", 4...):
    // spawned by hand: Process gives a child its own group, and a cancel ends the whole group
    var argv: [UnsafeMutablePointer<CChar>?] = args[3...].map { strdup($0) } + [nil]
    let err = posix_spawn(&child, args[3], nil, nil, &argv, environ)
    if err != 0 { throw Refusal("Couldn't start \(url(3).lastPathComponent): \(String(cString: strerror(err)))") }
    followParent(args[2])
    var status: Int32 = 0
    while waitpid(child, &status, 0) < 0 && errno == EINTR {}
    if status != 0 { sweep(args[2]) } // ffmpeg ends itself when Hunt stops listening
    exit(status & 0x7f == 0 ? status >> 8 & 0xff : 1)
  default: throw Refusal("usage: hunt-media probe|try|compress|check|finish|run <file> ...")
  }
} catch { fail(error) }
