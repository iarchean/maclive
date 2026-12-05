import Foundation
import Vision
import ImageIO
import CoreGraphics

struct VisionAnalysisResult: Codable {
    let frames: Int
    let visualDynamics: Double
    let peakVisualOffset: Int
    let sceneCuts: [Int]
    let detectedEvents: [String]
}

let eventKeywords: [(String, String)] = [
    ("RAMPAGE", "RAMPAGE"),
    ("ULTRA KILL", "ULTRA KILL"),
    ("PENTAKILL", "PENTAKILL"),
    ("QUADRA KILL", "QUADRA KILL"),
    ("TRIPLE KILL", "TRIPLE KILL"),
    ("DOUBLE KILL", "DOUBLE KILL"),
    ("GODLIKE", "GODLIKE"),
    ("MEGA KILL", "MEGA KILL"),
    ("FIRST BLOOD", "FIRST BLOOD"),
    ("CLUTCH", "CLUTCH"),
    ("ACE", "ACE"),
    ("TEAM WIPE", "TEAM WIPE"),
    ("CHICKEN DINNER", "吃鸡"),
    ("VICTORY", "VICTORY"),
    ("WINNER", "WINNER"),
    ("MVP", "MVP"),
    ("大吉大利", "吃鸡"),
    ("五杀", "五杀"),
    ("四杀", "四杀"),
    ("三杀", "三杀"),
    ("团灭", "团灭"),
    ("超神", "超神"),
    ("绝杀", "绝杀"),
    ("翻盘", "翻盘"),
    ("胜利", "胜利"),
]

func loadCGImage(at url: URL) -> CGImage? {
    guard let src = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
    return CGImageSourceCreateImageAtIndex(src, 0, nil)
}

func analyzeDirectory(_ dirPath: String) -> VisionAnalysisResult {
    let fm = FileManager.default
    let dirUrl = URL(fileURLWithPath: dirPath)
    let rawFiles = (try? fm.contentsOfDirectory(at: dirUrl, includingPropertiesForKeys: nil)) ?? []
    let frameFiles = rawFiles
        .filter { ["jpg", "jpeg", "png"].contains($0.pathExtension.lowercased()) }
        .sorted { $0.lastPathComponent < $1.lastPathComponent }

    guard !frameFiles.isEmpty else {
        return VisionAnalysisResult(
            frames: 0,
            visualDynamics: 0.0,
            peakVisualOffset: 0,
            sceneCuts: [],
            detectedEvents: []
        )
    }

    var prevPrint: VNFeaturePrintObservation? = nil
    var distances: [Double] = []
    var sceneCuts: [Int] = []
    var peakDist: Double = 0.0
    var peakOffset: Int = 0
    var matchedEvents = Set<String>()

    for (idx, fileUrl) in frameFiles.enumerated() {
        autoreleasepool {
            guard let cgImage = loadCGImage(at: fileUrl) else { return }

            let featureReq = VNGenerateImageFeaturePrintRequest()
            var requests: [VNRequest] = [featureReq]

            // Run fast ANE OCR on every 2nd frame to detect kill-feed / victory banners with minimal latency
            let textReq = VNRecognizeTextRequest()
            if idx % 2 == 0 {
                textReq.recognitionLevel = .fast
                textReq.usesLanguageCorrection = false
                textReq.recognitionLanguages = ["en-US", "zh-Hans"]
                requests.append(textReq)
            }

            let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
            do {
                try handler.perform(requests)
            } catch {
                return
            }

            if let obs = featureReq.results?.first as? VNFeaturePrintObservation {
                if let prev = prevPrint {
                    var dist: Float = 0.0
                    if (try? obs.computeDistance(&dist, to: prev)) != nil {
                        let d = Double(dist)
                        distances.append(d)
                        if d > peakDist {
                            peakDist = d
                            peakOffset = idx
                        }
                        // Strong neural semantic jump indicates a clean scene cut / camera switch
                        if d > 0.72 {
                            sceneCuts.append(idx)
                        }
                    }
                }
                prevPrint = obs
            }

            if idx % 2 == 0, let observations = textReq.results {
                for obs in observations {
                    guard let candidate = obs.topCandidates(1).first else { continue }
                    let upper = candidate.string.uppercased()
                    for (needle, label) in eventKeywords {
                        if upper.contains(needle) {
                            matchedEvents.insert(label)
                        }
                    }
                }
            }
        }
    }

    let avgDist = distances.isEmpty ? 0.0 : distances.reduce(0.0, +) / Double(distances.lenOrOne)
    // Combine average visual activity and peak intensity into a normalized 0..1 score
    let dynamics = min(1.0, (avgDist * 0.65 + peakDist * 0.35) / 0.85)

    return VisionAnalysisResult(
        frames: frameFiles.count,
        visualDynamics: (dynamics * 1000.0).rounded() / 1000.0,
        peakVisualOffset: peakOffset,
        sceneCuts: sceneCuts,
        detectedEvents: Array(matchedEvents).sorted()
    )
}

extension Array {
    var lenOrOne: Int { isEmpty ? 1 : count }
}

if CommandLine.arguments.count < 2 {
    fputs("Usage: maclive-vision <frames_dir>\n", stderr)
    exit(2)
}

let result = analyzeDirectory(CommandLine.arguments[1])
let encoder = JSONEncoder()
if let data = try? encoder.encode(result), let text = String(data: data, encoding: .utf8) {
    print(text)
} else {
    print("{\"frames\":0,\"visualDynamics\":0,\"peakVisualOffset\":0,\"sceneCuts\":[],\"detectedEvents\":[]}")
}
