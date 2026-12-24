import Foundation

@main
struct Tests {
    static func main() async throws {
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
        let crawl = try await driver.load(.crawl(""), project: project, executable: cli, credentials: credentials)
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
}
