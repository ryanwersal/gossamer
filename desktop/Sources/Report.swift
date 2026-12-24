import Foundation

enum Severity: String, Codable, CaseIterable, Sendable {
    case error, warn, info

    var label: String {
        switch self {
        case .error: "Error"
        case .warn: "Warning"
        case .info: "Info"
        }
    }

    var rank: Int {
        switch self {
        case .error: 0
        case .warn: 1
        case .info: 2
        }
    }
}

struct Finding: Codable, Equatable, Sendable {
    let url: String
    let rule: String
    let evidence: String
    let severity: Severity
}

struct Rule: Decodable, Sendable {
    struct Guidance: Decodable, Sendable {
        let why, fix, source, url: String
    }

    let id, description: String
    let guidance: Guidance?
}

struct Row: Identifiable, Sendable {
    let id: Int
    let finding: Finding
    var rank: Int { finding.severity.rank }
    var rule: String { finding.rule }
    var url: String { finding.url }
    var evidence: String { finding.evidence }

    static func precedes(_ a: Row, _ b: Row) -> Bool {
        if a.rank != b.rank { return a.rank < b.rank }
        if a.rule != b.rule { return a.rule < b.rule }
        if a.url != b.url { return a.url < b.url }
        if a.evidence != b.evidence { return a.evidence < b.evidence }
        return a.id < b.id
    }

    func finalID(in rows: [Row]) -> Int? {
        if let exact = rows.first(where: { $0.finding == finding }) { return exact.id }
        // Site analysis appends a referring URL to a heavy asset's evidence.
        guard rule == "asset.heavy" else { return nil }
        return rows.first { $0.rule == rule && $0.url == url }?.id
    }
}

struct Query: Equatable, Sendable {
    var rule: String?
    var level: Severity?
    var text = ""
    static let defaultOrder = [
        KeyPathComparator(\Row.rank), KeyPathComparator(\Row.rule),
        KeyPathComparator(\Row.url), KeyPathComparator(\Row.evidence),
    ]
    var order = defaultOrder
}

struct CrawlProgress: Decodable, Sendable {
    enum Phase: String, Decodable, Sendable {
        case discovery, crawl, analysis, links
    }

    let phase: Phase
    let completed, pending: Int
    let seconds: Double
    var findings: [Finding]

    var rate: Double? {
        guard phase == .crawl || phase == .links, seconds >= 1, completed > 0 else { return nil }
        return Double(completed) / seconds
    }

    var remaining: Double? {
        guard let rate, pending > 0, completed >= 5 else { return nil }
        return Double(pending) / rate
    }
}

struct Report: Identifiable, Sendable {
    let id = UUID()
    let title: String
    var detail: String
    private(set) var rows: [Row] = []
    let rules: [String: Rule]
    private(set) var counts: [Severity: Int] = [:]
    private var urls = Set<String>()
    private var totals: [String: Int] = [:]
    private(set) var progress: CrawlProgress?
    var affected: Int { urls.count }
    var status: String {
        let incomplete = [
            "crawl.limit", "http.failure", "http.incomplete", "sitemap.unavailable",
            "sitemap.invalid", "render.limit", "render.failed", "render.inconclusive",
        ]
        if byRule.contains(where: { incomplete.contains($0.id) }) { return "Coverage limited" }
        if counts[.error] != nil { return "Errors to resolve" }
        if counts[.warn] != nil { return "Warnings to review" }
        return rows.isEmpty ? "No findings reported" : "Informational only"
    }

    private(set) var byRule: [(id: String, count: Int)] = []

    init(title: String, detail: String, catalog: [Rule]) {
        self.title = title
        self.detail = detail
        rules = Dictionary(catalog.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
    }

    mutating func update(_ event: CrawlProgress) {
        append(event.findings)
        progress = event
        progress?.findings = []
    }

    mutating func append(_ findings: [Finding]) {
        guard !findings.isEmpty else { return }
        for finding in findings {
            rows.append(Row(id: rows.count, finding: finding))
            counts[finding.severity, default: 0] += 1
            totals[finding.rule, default: 0] += 1
            urls.insert(finding.url)
        }
        byRule = totals.sorted { lhs, rhs in
            lhs.value == rhs.value ? lhs.key < rhs.key : lhs.value > rhs.value
        }.map { (id: $0.key, count: $0.value) }
    }
}

// Serialize expensive sorts so a stream of filter changes cannot saturate the machine.
actor Filter {
    private var previous: (id: UUID, query: Query, count: Int, rows: [Row])?

    func matches(_ report: Report, _ query: Query) throws -> [Row] {
        try Task.checkCancellation()
        if report.progress == nil || previous?.id != report.id || previous?.query != query {
            previous = nil
        }
        let term = query.text.trimmingCharacters(in: .whitespacesAndNewlines)
        let ids = Set(
            report.byRule.lazy.filter { rule in
                rule.id.localizedCaseInsensitiveContains(term)
                    || report.rules[rule.id]?.description.localizedCaseInsensitiveContains(term) == true
            }.map(\.id))
        let filtered = try report.rows.dropFirst(previous?.count ?? 0).filter { row in
            if row.id.isMultiple(of: 512) { try Task.checkCancellation() }
            return (query.rule == nil || row.rule == query.rule)
                && (query.level == nil || row.finding.severity == query.level)
                && (term.isEmpty || ids.contains(row.rule) || row.url.localizedCaseInsensitiveContains(term)
                    || row.evidence.localizedCaseInsensitiveContains(term))
        }
        try Task.checkCancellation()
        let standard = query.order == Query.defaultOrder
        let added = standard ? filtered.sorted(by: Row.precedes) : filtered.sorted(using: query.order)
        let rows = merge(previous?.rows ?? [], added) { a, b in
            standard ? Row.precedes(a, b) : query.order.compare(a, b) == .orderedAscending
        }
        if report.progress != nil { previous = (report.id, query, report.rows.count, rows) }
        return rows
    }

    // Most live batches add only a few rows to a large, already sorted table.
    private func merge(_ old: [Row], _ added: [Row], before: (Row, Row) -> Bool) -> [Row] {
        if old.isEmpty { return added }
        if added.isEmpty { return old }
        var result: [Row] = []
        result.reserveCapacity(old.count + added.count)
        var start = 0
        for row in added {
            var low = start
            var high = old.count
            while low < high {
                let mid = low + (high - low) / 2
                if before(row, old[mid]) { high = mid } else { low = mid + 1 }
            }
            result.append(contentsOf: old[start..<low])
            result.append(row)
            start = low
        }
        result.append(contentsOf: old[start...])
        return result
    }
}

struct AuditError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

func webURL(_ value: String) -> URL? {
    guard let url = URL(string: value), let scheme = url.scheme?.lowercased(),
        scheme == "https" || scheme == "http", let host = url.host, !host.isEmpty,
        url.user == nil, url.password == nil
    else { return nil }
    return url
}
