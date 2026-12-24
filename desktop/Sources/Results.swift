import SwiftUI

extension Severity {
    var color: Color {
        switch self {
        case .error: .red
        case .warn: .orange
        case .info: .blue
        }
    }

    var symbol: String {
        switch self {
        case .error: "xmark.octagon.fill"
        case .warn: "exclamationmark.triangle.fill"
        case .info: "info.circle.fill"
        }
    }
}

struct Results: View {
    let report: Report
    let started: Date
    let cancel: () -> Void
    private struct Input: Equatable {
        let query: Query
        let count: Int
        let live: Bool
    }
    private var input: Input {
        Input(query: query, count: report.rows.count, live: report.progress != nil)
    }
    @State private var query = Query()
    @State private var applied: Input?
    @State private var sorting: Input?
    // Coalesce incoming batches during a slow sort. A user query always takes priority.
    private var requested: Input {
        if let sorting, sorting.live && input.live && sorting.query == query { return sorting }
        return input
    }
    @State private var filter = Filter()
    @State private var selected: Int?
    @State private var visible: [Row] = []
    @State private var inspecting = true
    @State private var exportError: String?

    var body: some View {
        NavigationSplitView {
            List(selection: $query.rule) {
                Section("Rules · \(report.byRule.count)") {
                    ForEach(report.byRule, id: \.id) { rule in
                        Text(rule.id).lineLimit(1)
                            .badge(rule.count)
                            .help(report.rules[rule.id]?.description ?? rule.id)
                            .tag(rule.id)
                    }
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) {
                Button {
                    query.rule = nil
                } label: {
                    HStack {
                        Image(systemName: "tray.full").foregroundStyle(Color.ocean)
                        Text("All rules").font(.headline)
                        Spacer()
                        Text(report.rows.count, format: .number).monospacedDigit()
                    }
                    .padding(10)
                    .background(
                        Color.ocean.opacity(query.rule == nil ? 0.10 : 0), in: RoundedRectangle(cornerRadius: 10)
                    )
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain).padding(10)
            }
            .navigationSplitViewColumnWidth(min: 190, ideal: 242, max: 360)

        } detail: {
            VStack(spacing: 0) {
                Breakdown(report: report, query: $query, started: started, cancel: cancel)
                Divider()
                findings
                Divider()
                HStack {
                    Text("\(visible.count) of \(report.rows.count) findings").monospacedDigit()
                    Spacer()
                    if query.rule != nil || query.level != nil || !query.text.isEmpty {
                        Button("Clear filters") { query = Query(order: query.order) }
                            .buttonStyle(.link)
                    }
                }
                .font(.callout).foregroundStyle(.secondary).padding(.horizontal).frame(height: 32)
            }
            .background(Color(nsColor: .windowBackgroundColor))
            .searchable(text: $query.text, prompt: "Search findings")
            .inspector(isPresented: $inspecting) {
                if let selected, let finding = visible.first(where: { $0.id == selected })?.finding {
                    Inspector(finding: finding, rule: report.rules[finding.rule])
                        .id(selected)
                        .inspectorColumnWidth(min: 260, ideal: 322, max: 480)
                } else {
                    ContentUnavailableView("No selection", systemImage: "sidebar.right")
                }
            }
            .toolbar {
                Button("Export filtered JSON", systemImage: "square.and.arrow.up") { export() }
                    .disabled(input.live || applied != input)
                    .help("Save matching findings as JSON").keyboardShortcut("s", modifiers: [.command, .shift])
                Button("Inspector", systemImage: "sidebar.right") { inspecting.toggle() }
                    .help("Show or hide finding details").keyboardShortcut("i", modifiers: [.option, .command])
            }
        }
        .task(id: requested) {
            let input = input
            sorting = input
            defer { if sorting == input { sorting = nil } }
            if !input.query.text.isEmpty && input.query.text != applied?.query.text {
                try? await Task.sleep(for: .milliseconds(160))
            }
            guard !Task.isCancelled else { return }
            guard let rows = try? await filter.matches(report, input.query), !Task.isCancelled else { return }
            if applied?.live == true && !input.live {
                let prior = visible.first { $0.id == selected }
                selected = prior?.finalID(in: rows)
            }
            applied = input
            visible = rows
            if !rows.contains(where: { $0.id == selected }) { selected = rows.first?.id }
        }
        .alert(
            "Couldn’t export",
            isPresented: .init(get: { exportError != nil }, set: { if !$0 { exportError = nil } })
        ) {
            Button("OK") {}
        } message: {
            Text(exportError ?? "")
        }
    }

    private var findings: some View {
        Table(visible, selection: $selected, sortOrder: $query.order) {
            TableColumn("Severity", value: \.rank) { row in
                Label {
                    Text(row.finding.severity.label)
                } icon: {
                    Image(systemName: row.finding.severity.symbol).foregroundStyle(row.finding.severity.color)
                }
            }.width(86)
            TableColumn("Rule", value: \.rule).width(min: 110, ideal: 155)
            TableColumn("URL or path", value: \.url) { row in
                Text(row.url).lineLimit(1).truncationMode(.middle)
            }.width(min: 160, ideal: 300)
            TableColumn("Evidence", value: \.evidence) { row in
                Text(row.evidence).lineLimit(1)
            }.width(min: 100, ideal: 170)
        }
        .contextMenu(forSelectionType: Int.self) { ids in
            if let id = ids.first, let row = visible.first(where: { $0.id == id }) {
                Button("Copy URL or path") { copy(row.url) }
                Button("Copy evidence") { copy(row.evidence) }
                if let target = webURL(row.url) { Link("Open in browser", destination: target) }
            }
        } primaryAction: { _ in
            inspecting = true
        }
        .overlay {
            if applied?.query != query || (visible.isEmpty && applied != input) {
                ProgressView().controlSize(.small)
            } else if input.live && report.rows.isEmpty {
                ContentUnavailableView(
                    "Waiting for findings", systemImage: "antenna.radiowaves.left.and.right",
                    description: Text("New detections will appear here as the audit runs."))
            } else if report.rows.isEmpty {
                ContentUnavailableView(
                    "No findings reported", systemImage: "checkmark.circle",
                    description: Text("The report contains no findings under the applied policy."))
            } else if visible.isEmpty {
                ContentUnavailableView(
                    "No matches", systemImage: "magnifyingglass",
                    description: Text("Change the rule, severity or search text."))
            }
        }
    }

    private func export() {
        guard !input.live, applied == input else { return }
        let rows = visible
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.json]
        panel.nameFieldStringValue = "gossamer-findings.json"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task {
            do {
                try await Task.detached {
                    let encoder = JSONEncoder()
                    encoder.outputFormatting = [.prettyPrinted, .withoutEscapingSlashes, .sortedKeys]
                    try encoder.encode(rows.map(\.finding)).write(to: url, options: .atomic)
                }.value
            } catch {
                exportError = error.localizedDescription
            }
        }
    }
}

private struct LiveStatus: View {
    let progress: CrawlProgress
    let started: Date
    let cancel: () -> Void

    private var title: String {
        switch progress.phase {
        case .discovery: "Reading robots and sitemaps"
        case .crawl: "Crawling URLs"
        case .analysis: "Analyzing the site"
        case .links: progress.pending == 0 ? "Finishing report" : "Checking links"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack {
                ProgressView().controlSize(.small)
                Text(title).font(.headline)
                Text("Live").font(.caption.weight(.semibold)).padding(.horizontal, 7).padding(.vertical, 2)
                    .foregroundStyle(Color.ocean).background(Color.ocean.opacity(0.11), in: Capsule())
                    .help("Findings are provisional until the audit finishes.")
                Spacer()
                Text(started, style: .timer).foregroundStyle(.secondary)
                Button("Cancel", role: .cancel, action: cancel).keyboardShortcut(.cancelAction)
            }
            if progress.phase == .crawl || progress.phase == .links {
                let total = progress.completed + progress.pending
                if total > 0 {
                    ProgressView(value: Double(progress.completed), total: Double(total))
                        .accessibilityLabel("Known work completed")
                }
                ViewThatFits(in: .horizontal) {
                    HStack {
                        counts
                        Spacer(minLength: 12)
                        estimate
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        counts
                        estimate
                    }
                }
                .font(.callout).foregroundStyle(.secondary)
                .lineLimit(1)
            }
        }
        .monospacedDigit()
    }

    private var counts: some View {
        HStack(spacing: 12) {
            Text("\(progress.completed) checked")
            Text("\(progress.pending) pending")
        }
    }

    private var estimate: some View {
        HStack(spacing: 12) {
            if let rate = progress.rate {
                Text("\(rate, format: .number.precision(.fractionLength(1)))/s")
            }
            if let remaining = progress.remaining {
                let time = Duration.seconds(remaining).formatted(
                    .units(allowed: [.hours, .minutes, .seconds], maximumUnitCount: 2))
                Text("~\(time) in queue")
                    .help("At this phase’s average rate. New discoveries can extend the queue.")
            }
        }
    }
}

private struct Breakdown: View {
    let report: Report
    @Binding var query: Query
    let started: Date
    let cancel: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let progress = report.progress {
                LiveStatus(progress: progress, started: started, cancel: cancel)
            } else {
                HStack {
                    Text(report.status).font(.headline)
                    Spacer()
                    Text("\(report.affected) affected URLs").foregroundStyle(.secondary)
                }
            }
            HStack(spacing: 8) {
                metric(nil, "All findings", report.rows.count, "chart.bar.fill", .ocean)
                ForEach(Severity.allCases, id: \.self) { value in
                    let title = value == .info ? "Info" : value.label + "s"
                    metric(value, title, report.counts[value, default: 0], value.symbol, value.color)
                }
            }
            GeometryReader { geo in
                HStack(spacing: 0) {
                    ForEach(Severity.allCases, id: \.self) { value in
                        let count = report.counts[value, default: 0]
                        value.color.frame(
                            width: geo.size.width * CGFloat(count) / CGFloat(max(1, report.rows.count)))
                    }
                }
            }
            .frame(height: 6)
            .background(.quaternary)
            .clipShape(Capsule())
            .accessibilityHidden(true)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
        .background(Color(nsColor: .controlBackgroundColor))
    }

    private func metric(_ value: Severity?, _ title: String, _ count: Int, _ symbol: String, _ color: Color)
        -> some View
    {
        Button {
            if value == nil {
                query = Query(order: query.order)
            } else {
                query.level = query.level == value ? nil : value
            }
        } label: {
            VStack(alignment: .leading, spacing: 5) {
                ViewThatFits(in: .horizontal) {
                    Label {
                        Text(title).font(.callout)
                    } icon: {
                        Image(systemName: symbol).foregroundStyle(color)
                    }
                    Image(systemName: symbol).foregroundStyle(color).accessibilityLabel(title)
                }
                Text(count, format: .number)
                    .font(.system(size: 25, weight: .semibold, design: .rounded)).monospacedDigit()
                    .lineLimit(1).minimumScaleFactor(0.55)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(10)
            .background(color.opacity(query.level == value ? 0.12 : 0.045), in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(color.opacity(query.level == value ? 0.6 : 0)))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(value == nil ? "Clear all filters" : "Toggle the severity filter")
        .accessibilityAddTraits(query.level == value ? .isSelected : [])
    }
}

@MainActor
private func copy(_ value: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(value, forType: .string)
}

private struct Inspector: View {
    let finding: Finding
    let rule: Rule?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                VStack(alignment: .leading, spacing: 9) {
                    HStack(spacing: 6) {
                        Image(systemName: finding.severity.symbol).foregroundStyle(finding.severity.color)
                        Text(finding.severity.label)
                    }.font(.headline)
                    Text(rule?.description ?? finding.rule)
                        .font(.title2.weight(.semibold))
                    if rule != nil {
                        Text(finding.rule).font(.callout.monospaced()).foregroundStyle(.secondary)
                    }
                }
                Divider()
                field("URL or path", value: finding.url, target: webURL(finding.url))
                if !finding.evidence.isEmpty { field("Evidence", value: finding.evidence) }
                if let guide = rule?.guidance {
                    Divider()
                    section("Why it matters", guide.why)
                    section("What to do", guide.fix)
                    if let url = webURL(guide.url) {
                        Link(destination: url) {
                            Label(guide.source, systemImage: "arrow.up.right.square")
                                .multilineTextAlignment(.leading)
                        }
                        .help(guide.url)
                    }
                }
            }
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(20)
        }
    }

    private func field(_ title: String, value: String, target: URL? = nil) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(title).font(.headline)
                Spacer()
                if let url = target {
                    Link(destination: url) { Image(systemName: "safari") }.help("Open in browser")
                }
                Button {
                    copy(value)
                } label: {
                    Image(systemName: "doc.on.doc")
                }
                .buttonStyle(.borderless).help("Copy \(title.lowercased())")
            }
            Text(value).font(.callout.monospaced()).lineSpacing(3)
        }
    }

    private func section(_ heading: String, _ text: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(heading).font(.headline)
            Text(text).lineSpacing(3)
        }
    }
}
