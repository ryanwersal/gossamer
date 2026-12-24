import Foundation
import SwiftUI

@main
struct Tests {
    @MainActor
    static func main() async throws {
        try await liveResults()
        tableUpdates()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let cli = URL(fileURLWithPath: CommandLine.arguments[1])
        let driver = Driver()
        let report = directory.appendingPathComponent("audit.json")
        let config = directory.appendingPathComponent("gossamer.toml")
        let project = Project(folder: directory)
        let sample = """
            [
             {"url":"docs/page.md","rule":"site.byline","severity":"info","evidence":"author"},
             {"url":"https://example.org/","rule":"title.missing","severity":"error","evidence":"empty"},
             {"url":"https://example.org/","rule":"title.missing","severity":"error","evidence":"empty"},
             {"url":"https://example.org/two","rule":"title.missing","severity":"warn","evidence":"head"}
            ]
            """
        try sample.write(to: report, atomically: true, encoding: .utf8)
        try """
        [[custom_rules]]
        id = "site.byline"
        severity = "info"
        selector = ".author"
        """.write(to: config, atomically: true, encoding: .utf8)
        let audit = try await driver.load(.report(report), project: project, executable: cli)
        precondition(audit.rows.count == 4 && audit.affected == 3 && audit.counts[.error] == 2)
        precondition(audit.byRule.first?.id == "title.missing" && audit.byRule.first?.count == 3)
        precondition(audit.rules["title.missing"]?.guidance?.url.hasPrefix("https://") == true)
        precondition(audit.rules["site.byline"]?.description.contains(".author") == true)
        let filter = Filter()
        let rows = try await filter.matches(audit, Query(rule: "title.missing", level: .error, text: "EMPTY"))
        precondition(rows.map(\.id) == [1, 2])
        let reversed = try await filter.matches(
            audit, Query(order: [KeyPathComparator(\Row.rank, order: .reverse)]))
        precondition(reversed.first?.finding.severity == .info)
        let imported = try await driver.load(.report(report), project: project, executable: nil)
        precondition(imported.rows.count == 4 && imported.rules.isEmpty)
        precondition(webURL("file:///tmp/file") == nil && webURL("https://person:password@example.org/") == nil)
        precondition(webURL("https://example.org/d?x=1") != nil)
        let target = try Source.crawl("").arguments()
        precondition(target == ["crawl"])
        let snapshot = directory.appendingPathComponent("saved.db")
        let args = try Source.snapshot(snapshot).arguments()
        precondition(args == ["lint", snapshot.path])
        try "[]".write(to: report, atomically: true, encoding: .utf8)
        let empty = try await driver.load(.report(report), project: project, executable: cli)
        precondition(empty.rows.isEmpty)
        try "{}".write(to: report, atomically: true, encoding: .utf8)
        do {
            _ = try await driver.load(.report(report), project: project, executable: cli)
            fatalError("Malformed report accepted")
        } catch is AuditError {}
        let invalid = directory.appendingPathComponent("invalid.toml")
        try "[invalid".write(to: invalid, atomically: true, encoding: .utf8)
        do {
            _ = try await driver.load(
                .crawl(""), project: Project(folder: directory, config: invalid), executable: cli)
            fatalError("Invalid explicit configuration accepted")
        } catch let failure as AuditError {
            precondition(failure.localizedDescription.contains("invalid.toml"))
        }
        let base = directory.appendingPathComponent("base.toml")
        try """
        [crawl]
        url = "\(CommandLine.arguments[2])"
        [auth.basic]
        username_env = "GOSSAMER_USERNAME"
        password_env = "GOSSAMER_PASSWORD"
        [rules]
        preset = "none"
        "title.missing" = "error"
        """.write(to: base, atomically: true, encoding: .utf8)
        try "extends = 'base.toml'".write(to: config, atomically: true, encoding: .utf8)
        let credentials = ["GOSSAMER_USERNAME": "abc", "GOSSAMER_PASSWORD": "def"]
        let gate = CommandLine.arguments[3]
        let (events, notifier) = AsyncStream<Void>.makeStream()
        let running = Task {
            defer { notifier.finish() }
            return try await driver.load(
                .crawl(""), project: project, executable: cli, credentials: credentials
            ) { update in
                if !update.rows.isEmpty { notifier.yield(()) }
            }
        }
        for await _ in events {
            running.cancel()
            break
        }
        do {
            _ = try await running.value
            fatalError("Cancelled crawl returned a report")
        } catch is CancellationError {}

        var preview: Report?
        let crawl = try await driver.load(.crawl(""), project: project, executable: cli, credentials: credentials)
        {
            update in
            guard update.progress?.phase == .crawl, update.progress?.completed == 1 else { return }
            precondition(update.progress?.pending == 1)
            precondition(update.rows.map(\.rule) == ["title.missing"] && update.counts[.error] == 1)
            precondition(update.rules["title.missing"]?.guidance != nil)
            preview = update
            precondition(FileManager.default.createFile(atPath: gate, contents: nil))
        }
        precondition(crawl.id == preview?.id && crawl.progress == nil)
        precondition(crawl.rows.count == 1 && crawl.rows.first?.rule == "title.missing")
        precondition(crawl.counts[.error] == 1)
        let capture = Process()
        capture.executableURL = cli
        capture.currentDirectoryURL = directory
        capture.environment = credentials
        capture.arguments = ["crawl", "--snapshot", snapshot.path, "--fail-on", "never"]
        try capture.run()
        capture.waitUntilExit()
        precondition(capture.terminationStatus == 0)
        let replay = try await driver.load(.snapshot(snapshot), project: project, executable: cli)
        precondition(replay.rows.count == 1 && replay.rows.first?.url == crawl.rows.first?.url)
        print("Desktop reports, authenticated crawl, configuration and snapshot checks passed")
    }

    @MainActor
    static func tableUpdates() {
        _ = NSApplication.shared
        var selected: Int? = 0
        var order = Query.defaultOrder
        let sample = Finding(url: "/a", rule: "b", evidence: "", severity: .warn)
        func view(_ rows: [Row]) -> FindingsTable {
            FindingsTable(
                rows: rows, revision: UUID(), selection: Binding(get: { selected }, set: { selected = $0 }),
                order: Binding(get: { order }, set: { order = $0 }), inspect: {})
        }
        let initial = view([Row(id: 0, finding: sample)])
        let table = initial.makeTable()
        table.apply(initial)
        precondition(table.selectedRow == 0)
        let batch = (0..<100_000).reversed().map { Row(id: $0, finding: sample) }
        table.apply(view(batch))
        precondition(table.numberOfRows == batch.count && table.selectedRow == batch.count - 1)
        table.selectRowIndexes(IndexSet(integer: 42), byExtendingSelection: false)
        precondition(selected == batch[42].id)
        table.sortDescriptors = [NSSortDescriptor(key: "URL or path", ascending: false)]
        precondition(order.first == KeyPathComparator(\Row.url, order: .reverse))
        table.apply(view(Array(batch.reversed())))
        precondition(table.selectedRow == selected)
    }

    static func liveResults() async throws {
        var feed = LiveFeed(Report(title: "Sample", detail: "Live", catalog: []))
        let line = """
            {"phase":"crawl","completed":10,"pending":20,"seconds":5,"findings":[{"rule":"b","severity":"warn","url":"/café","evidence":"later"}]}

            """
        let bytes = Data(line.utf8)
        let cut = bytes.firstIndex(of: 0xc3)! + 1
        let partial = try feed.consume(bytes.prefix(cut))
        precondition(!partial && feed.report.rows.isEmpty)
        let consumed = try feed.consume(
            bytes.suffix(from: cut) + Data(line.replacingOccurrences(of: "later", with: "earlier").utf8))
        precondition(consumed && feed.report.rows.count == 2 && feed.report.affected == 1)
        precondition(feed.report.progress?.rate == 2 && feed.report.progress?.remaining == 10)
        let filter = Filter()
        let first = try await filter.matches(feed.report, Query())
        precondition(first.map(\.id) == [1, 0])
        feed.report.append([
            Finding(url: "/z", rule: "a", evidence: "", severity: .warn),
            Finding(url: "/a", rule: "b", evidence: "", severity: .warn),
            Finding(url: "/z", rule: "z", evidence: "", severity: .error),
            Finding(url: "/a", rule: "a", evidence: "", severity: .info),
        ])
        let rows = try await filter.matches(feed.report, Query())
        precondition(rows.map(\.id) == [4, 2, 3, 1, 0, 5])
        let completed = rows.enumerated().map { Row(id: $0.offset, finding: $0.element.finding) }
        precondition(first[0].finalID(in: completed) == 3)
        let asset = Row(
            id: 0, finding: Finding(url: "/a.gif", rule: "asset.heavy", evidence: "big", severity: .warn))
        let enriched = Row(
            id: 3,
            finding: Finding(url: "/a.gif", rule: "asset.heavy", evidence: "big, linked from /", severity: .warn))
        precondition(asset.finalID(in: [enriched]) == enriched.id)
        let matches = try await filter.matches(feed.report, Query(rule: "b", level: .warn, text: "café"))
        precondition(matches.map(\.id) == [1, 0])
        let reverse = Query(order: [KeyPathComparator(\Row.url, order: .reverse)])
        _ = try await filter.matches(feed.report, reverse)
        feed.report.append([Finding(url: "/d", rule: "c", evidence: "", severity: .warn)])
        let merged = try await filter.matches(feed.report, reverse)
        let full = try await Filter().matches(feed.report, reverse)
        precondition(merged.map(\.id) == full.map(\.id))
    }
}
