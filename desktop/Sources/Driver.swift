import Foundation

struct Project: Sendable {
    var folder: URL?
    var config: URL?

    var arguments: [String] {
        if let config { return ["--config", config.path] }
        return []
    }

    var configName: String {
        if let config { return config.lastPathComponent }
        if let folder, FileManager.default.fileExists(atPath: folder.appendingPathComponent("gossamer.toml").path)
        {
            return "gossamer.toml"
        }
        return "CLI defaults"
    }
}

enum Source: Sendable {
    case crawl(String)
    case snapshot(URL)
    case report(URL)

    var title: String {
        switch self {
        case .crawl(let target): webURL(target)?.host ?? "Project crawl"
        case .snapshot(let url), .report(let url): url.lastPathComponent
        }
    }

    func arguments() throws -> [String] {
        switch self {
        case .crawl(let target):
            if target.isEmpty { return ["crawl"] }
            guard webURL(target) != nil else {
                throw AuditError("Enter an HTTP or HTTPS URL without embedded credentials.")
            }
            return ["crawl", target]
        case .snapshot(let file): return ["lint", file.path]
        case .report: return []
        }
    }
}

struct LiveFeed {
    var report: Report
    private var pending = Data()

    init(_ report: Report) { self.report = report }

    mutating func consume(_ bytes: Data) throws -> Bool {
        pending.append(bytes)
        guard let end = pending.lastIndex(of: 10) else { return false }
        let decoder = JSONDecoder()
        for line in pending[...end].split(separator: 10) {
            try Task.checkCancellation()
            report.update(try decoder.decode(CrawlProgress.self, from: line))
        }
        pending.removeSubrange(...end)
        return true
    }
}

actor Driver {
    typealias Publish = @MainActor @Sendable (Report) -> Void

    static var installed: URL? {
        let prefixes = ["/opt/homebrew/bin", "/usr/local/bin"]
        #if arch(arm64)
            let search = prefixes
        #else
            let search = prefixes.reversed()
        #endif
        return search.map { URL(fileURLWithPath: $0 + "/gossamer") }
            .first { FileManager.default.isExecutableFile(atPath: $0.path) }
    }

    private func stop(_ process: Process) {
        if process.isRunning { process.terminate() }
    }

    private func follow(_ file: URL, report: Report, publish: Publish) async throws {
        let reader = try FileHandle(forReadingFrom: file)
        defer { try? reader.close() }
        var feed = LiveFeed(report)
        while !Task.isCancelled {
            if let bytes = try reader.readToEnd(), try feed.consume(bytes) {
                await publish(feed.report)
            }
            try await Task.sleep(for: .milliseconds(300))
        }
    }

    private func run(
        _ executable: URL, _ arguments: [String], in directory: URL, scratch: URL,
        credentials: [String: String] = [:], live: Report? = nil, publish: @escaping Publish = { _ in }
    ) async throws -> (Data, String) {
        try Task.checkCancellation()
        let process = Process()
        process.executableURL = executable
        let result = scratch.appendingPathComponent("report.json")
        process.arguments = arguments + (live == nil ? [] : ["--progress", "--output", result.path])
        process.currentDirectoryURL = directory
        let allowed = ["HOME", "TMPDIR", "USER", "LANG", "NODE_PATH", "PLAYWRIGHT_BROWSERS_PATH"]
        var environment = ProcessInfo.processInfo.environment.filter { allowed.contains($0.key) }
        environment["PATH"] = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        process.environment = environment.merging(credentials) { _, supplied in supplied }
        process.standardInput = FileHandle.nullDevice

        // Files keep a verbose CLI or large report from filling a pipe while we wait.
        let out = scratch.appendingPathComponent("stdout")
        let err = scratch.appendingPathComponent("stderr")
        try Data().write(to: out)
        try Data().write(to: err)
        let stdout = try FileHandle(forWritingTo: out)
        let stderr = try FileHandle(forWritingTo: err)
        defer {
            try? stdout.close()
            try? stderr.close()
        }
        process.standardOutput = stdout
        process.standardError = stderr
        let updates = Task {
            if let live {
                try await follow(out, report: live, publish: publish)
            }
        }
        defer { updates.cancel() }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (exit: CheckedContinuation<Void, Error>) in
                process.terminationHandler = { _ in exit.resume() }
                do {
                    try Task.checkCancellation()
                    try process.run()
                } catch {
                    exit.resume(throwing: error)
                }
            }
        } onCancel: {
            Task { await self.stop(process) }
        }
        updates.cancel()
        _ = await updates.result
        try Task.checkCancellation()
        let message = try String(contentsOf: err, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        guard process.terminationReason == .exit, process.terminationStatus == 0 else {
            if live != nil && message.contains("unexpected argument '--progress'") {
                throw AuditError("Update the Gossamer CLI in Homebrew to enable live crawls.")
            }
            throw AuditError(message.isEmpty ? "Gossamer stopped unexpectedly." : String(message.prefix(2000)))
        }
        return (try Data(contentsOf: live == nil ? out : result), message)
    }

    func load(
        _ source: Source, project: Project, executable: URL?,
        credentials: [String: String] = [:], publish: @escaping Publish = { _ in }
    ) async throws -> Report {
        let manager = FileManager.default
        let scratch = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try manager.createDirectory(
            at: scratch, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? manager.removeItem(at: scratch) }
        let directory = project.folder ?? scratch
        let catalog: [Rule]
        let args = try source.arguments()
        do {
            guard let executable else {
                throw AuditError("Install ryanwersal/tools/gossamer with Homebrew or choose the CLI in Settings.")
            }
            let (data, _) = try await run(
                executable, ["rules", "--format", "json"] + project.arguments,
                in: directory, scratch: scratch)
            catalog = try JSONDecoder().decode([Rule].self, from: data)
        } catch {
            try Task.checkCancellation()
            guard case .report = source else {
                if error is DecodingError {
                    throw AuditError("Update the Gossamer CLI to match the app in Homebrew.")
                }
                throw error
            }
            catalog = []
        }
        let data: Data
        var report = Report(title: source.title, detail: project.configName, catalog: catalog)
        if case .report(let url) = source {
            data = try Data(contentsOf: url, options: .mappedIfSafe)
            report.detail = catalog.isEmpty ? "Saved report · Rule guide unavailable" : "Saved report"
        } else {
            guard let executable else { throw AuditError("Choose the Gossamer CLI in Settings.") }
            let live: Report? = if case .crawl = source { report } else { nil }
            let output = try await run(
                executable, args + project.arguments + ["--format", "json", "--fail-on", "never"],
                in: directory, scratch: scratch, credentials: credentials, live: live, publish: publish)
            data = output.0
            report.detail = output.1.components(separatedBy: "\n").first ?? project.configName
        }
        try Task.checkCancellation()
        do {
            report.append(try JSONDecoder().decode([Finding].self, from: data))
        } catch {
            throw AuditError(
                "Expected a Gossamer JSON report with a URL, rule, evidence and severity for every finding.")
        }
        try Task.checkCancellation()
        return report
    }
}
