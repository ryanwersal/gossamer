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

struct Finding: Codable, Sendable {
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
}

struct Query: Equatable, Sendable {
    var rule: String?
    var level: Severity?
    var text = ""
    var order = [KeyPathComparator(\Row.rank)]
}

struct Report: Identifiable, Sendable {
    let id = UUID()
    let title: String
    let detail: String
    let rows: [Row]
    let rules: [String: Rule]
    let counts: [Severity: Int]
    let affected: Int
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

    let byRule: [(id: String, count: Int)]

    init(title: String, detail: String, data: Data, catalog: [Rule]) throws {
        self.title = title
        self.detail = detail
        let findings: [Finding]
        do {
            findings = try JSONDecoder().decode([Finding].self, from: data)
        } catch {
            throw AuditError(
                "Expected a Gossamer JSON report with a URL, rule, evidence and severity for every finding.")
        }
        rules = Dictionary(catalog.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        rows = findings.enumerated().map { Row(id: $0.offset, finding: $0.element) }
        var counts: [Severity: Int] = [:]
        var urls = Set<String>()
        var totals: [String: Int] = [:]
        for finding in findings {
            counts[finding.severity, default: 0] += 1
            totals[finding.rule, default: 0] += 1
            urls.insert(finding.url)
        }
        self.counts = counts
        affected = urls.count
        byRule = totals.sorted { lhs, rhs in
            lhs.value == rhs.value ? lhs.key < rhs.key : lhs.value > rhs.value
        }.map { (id: $0.key, count: $0.value) }
    }

}

// Serialize expensive sorts so a stream of filter changes cannot saturate the machine.
actor Filter {
    func matches(_ report: Report, _ query: Query) throws -> [Row] {
        try Task.checkCancellation()
        let term = query.text.trimmingCharacters(in: .whitespacesAndNewlines)
        let ids = Set(
            report.byRule.lazy.filter { rule in
                rule.id.localizedCaseInsensitiveContains(term)
                    || report.rules[rule.id]?.description.localizedCaseInsensitiveContains(term) == true
            }.map(\.id))
        let filtered = try report.rows.filter { row in
            if row.id.isMultiple(of: 512) { try Task.checkCancellation() }
            return (query.rule == nil || row.rule == query.rule)
                && (query.level == nil || row.finding.severity == query.level)
                && (term.isEmpty || ids.contains(row.rule) || row.url.localizedCaseInsensitiveContains(term)
                    || row.evidence.localizedCaseInsensitiveContains(term))
        }
        try Task.checkCancellation()
        if query.order == [KeyPathComparator(\Row.rank)] {
            let groups = Dictionary(grouping: filtered) { $0.finding.severity }
            return Severity.allCases.flatMap { groups[$0] ?? [] }
        }
        return filtered.sorted(using: query.order)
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
