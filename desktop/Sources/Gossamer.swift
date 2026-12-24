import SwiftUI
import UniformTypeIdentifiers

@main
struct Gossamer: App {
    var body: some Scene {
        Window("Gossamer", id: "audit") {
            Workbench()
                .frame(minWidth: 870, minHeight: 580)
                .tint(.ocean)
        }
        .defaultSize(width: 1260, height: 790)
        .commands { SidebarCommands() }

        Settings { SettingsView() }
    }
}

extension Color {
    static let ocean = Color(red: 0.04, green: 0.52, blue: 0.55)
}

@MainActor
func choose(_ title: String, folder: Bool = false, types: [UTType] = [], start: URL? = nil) -> URL? {
    let panel = NSOpenPanel()
    panel.title = title
    panel.directoryURL = start
    panel.canChooseDirectories = folder
    panel.canChooseFiles = !folder
    panel.allowedContentTypes = types
    return panel.runModal() == .OK ? panel.url : nil
}

struct SettingsView: View {
    @AppStorage("executable") private var path = ""

    var body: some View {
        Form {
            Section("Gossamer CLI") {
                Text(path.isEmpty ? Driver.installed?.path ?? "CLI not found" : path)
                    .textSelection(.enabled)
                    .font(.body.monospaced())
                HStack {
                    Button("Choose executable…") {
                        if let cli = choose("Select a trusted Gossamer executable") { path = cli.path }
                    }
                    Button("Use Homebrew") { path = "" }.disabled(path.isEmpty)
                }
            }
            Text(
                "Only select a binary you trust. Gossamer runs it in your project folder with your user permissions."
            )
            .foregroundStyle(.secondary)
        }
        .formStyle(.grouped)
        .frame(width: 460, height: 240)
    }
}

struct Workbench: View {
    @AppStorage("executable") private var executable = ""
    @State private var project = Project()
    @State private var address = ""
    @State private var report: Report?
    @State private var activity: String?
    @State private var started = Date.now
    @State private var driver = Driver()
    @State private var task: Task<Void, Never>?
    @State private var error: String?
    @State private var presenting = false

    var body: some View {
        Group {
            if let report {
                Results(report: report, started: started, cancel: stop)
                    .id(report.id)
                    .navigationTitle(report.title)
                    .navigationSubtitle(report.detail)
            } else if activity == nil {
                launcher
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(WelcomeBackground())
            } else {
                Color(nsColor: .windowBackgroundColor)
            }
        }
        .disabled(activity != nil && report?.progress == nil)
        .overlay {
            if let activity, report?.progress == nil {
                VStack(spacing: 16) {
                    ProgressView()
                    Text(activity).font(.headline)
                    Text(started, style: .timer).monospacedDigit().foregroundStyle(.secondary)
                    Button("Cancel", role: .cancel) { stop() }.keyboardShortcut(.cancelAction)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(.regularMaterial)
            }
        }
        .toolbar {
            if report != nil {
                ToolbarItemGroup(placement: .primaryAction) {
                    Button("New audit", systemImage: "plus") { presenting = true }
                        .keyboardShortcut("n")
                        .help("New audit").disabled(activity != nil)
                    Button("Open report", systemImage: "folder") { open() }
                        .keyboardShortcut("o")
                        .help("Open JSON report or snapshot").disabled(activity != nil)
                }
            }
        }
        .sheet(isPresented: $presenting) { launcher }
        .alert(
            "Couldn’t open the audit", isPresented: .init(get: { error != nil }, set: { if !$0 { error = nil } })
        ) {
            Button("OK") {}
        } message: {
            Text(error ?? "")
        }
        .onDisappear { stop() }
        .onOpenURL { url in
            if url.isFileURL && url.pathExtension.lowercased() == "json" { start(.report(url)) }
        }
    }

    private var launcher: some View {
        LaunchView(
            project: $project, address: $address, isSheet: presenting,
            cancel: { presenting = false }, open: open, start: start)
    }

    private func open() {
        let types = ["json", "db", "sqlite", "sqlite3"].compactMap { UTType(filenameExtension: $0) }
        guard let file = choose("Open a JSON report or SQLite snapshot", types: types, start: project.folder)
        else { return }
        start(file.pathExtension.lowercased() == "json" ? .report(file) : .snapshot(file))
    }

    private func stop() {
        task?.cancel()
    }

    private func start(_ source: Source, credentials: [String: String] = [:]) {
        guard activity == nil else {
            error = "An audit is running. Cancel it or wait for it to finish before opening another report."
            return
        }
        started = .now
        presenting = false
        switch source {
        case .report: activity = "Opening \(source.title)"
        case .snapshot: activity = "Checking \(source.title) offline"
        case .crawl: activity = "Crawling \(source.title)"
        }
        let cli = executable.isEmpty ? Driver.installed : URL(fileURLWithPath: executable)
        let previous = report
        task = Task {
            do {
                let loaded = try await driver.load(
                    source, project: project, executable: cli, credentials: credentials
                ) { update in
                    if !Task.isCancelled { report = update }
                }
                try Task.checkCancellation()
                report = loaded
            } catch {
                report = previous
                if !Task.isCancelled { self.error = error.localizedDescription }
            }
            activity = nil
            task = nil
        }
    }
}

struct LaunchView: View {
    @Binding var project: Project
    @Binding var address: String
    let isSheet: Bool
    let cancel: () -> Void
    let open: () -> Void
    let start: (Source, [String: String]) -> Void

    private func clearCredentials() {
        username = ""
        password = ""
        auth = false
    }

    @State private var username = ""
    @State private var password = ""
    @State private var auth = false

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(spacing: 12) {
                Image(nsImage: NSApplication.shared.applicationIconImage)
                    .resizable().frame(width: 68, height: 68)
                VStack(alignment: .leading, spacing: 3) {
                    Text(isSheet ? "New audit" : "Gossamer")
                        .font(.system(size: 28, weight: .semibold, design: .rounded))
                    Text("Crawl a website or inspect a saved audit.").foregroundStyle(.secondary)
                }
            }
            VStack(alignment: .leading, spacing: 8) {
                Text("Starting URL").font(.headline)
                TextField(
                    project.configName == "CLI defaults"
                        ? "https://example.com" : "Use crawl.url from configuration", text: $address
                )
                .textFieldStyle(.roundedBorder).controlSize(.large)
                HStack {
                    Button {
                        if let url = choose("Choose project folder", folder: true, start: project.folder) {
                            clearCredentials()
                            project = Project(folder: url)
                        }
                    } label: {
                        Label(project.folder?.lastPathComponent ?? "Project folder…", systemImage: "folder")
                    }
                    .help(project.folder?.path ?? "Choose a working directory for the CLI")
                    Button {
                        if let url = choose(
                            "Choose Gossamer configuration", types: [UTType(filenameExtension: "toml") ?? .data],
                            start: project.folder)
                        {
                            clearCredentials()
                            if project.folder == nil { project.folder = url.deletingLastPathComponent() }
                            project.config = url
                        }
                    } label: {
                        Label(
                            project.configName == "CLI defaults" ? "Choose config…" : project.configName,
                            systemImage: "slider.horizontal.3")
                    }
                    .help(project.config?.path ?? "Use a TOML file instead of automatic discovery")
                    if project.folder != nil || project.config != nil {
                        Button("Reset") {
                            project = Project()
                            clearCredentials()
                        }.buttonStyle(.link)
                    }
                }
                .lineLimit(1)
                Text(project.folder?.path ?? "Choose a folder to use its gossamer.toml automatically.")
                    .font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
            if project.configName != "CLI defaults" {
                DisclosureGroup("Basic authentication", isExpanded: $auth) {
                    HStack {
                        TextField("Username", text: $username)
                        SecureField("Password", text: $password)
                    }.textFieldStyle(.roundedBorder)
                    Text(
                        "Requires [auth.basic] configured for GOSSAMER_USERNAME and GOSSAMER_PASSWORD. Credentials are passed to this crawl only."
                    )
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            HStack {
                Button("Open report or snapshot…", action: open).keyboardShortcut("o")
                Spacer()
                if isSheet { Button("Cancel", action: cancel).keyboardShortcut(.cancelAction) }
                Button("Start crawl") {
                    let credentials =
                        auth && project.configName != "CLI defaults"
                        ? ["GOSSAMER_USERNAME": username, "GOSSAMER_PASSWORD": password] : [:]
                    username = ""
                    password = ""
                    start(.crawl(address.trimmingCharacters(in: .whitespacesAndNewlines)), credentials)
                }
                .keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent)
                .disabled((address.isEmpty && project.configName == "CLI defaults") || (auth && username.isEmpty))
            }.controlSize(.large)
        }
        .padding(30)
        .frame(width: 540)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 22))
        .overlay(RoundedRectangle(cornerRadius: 22).stroke(.primary.opacity(0.08)))
        .shadow(color: .black.opacity(isSheet ? 0 : 0.07), radius: 32, y: 12)
    }
}

struct WelcomeBackground: View {
    var body: some View {
        ZStack {
            Color(nsColor: .windowBackgroundColor)
            LinearGradient(
                colors: [.indigo.opacity(0.22), .cyan.opacity(0.07), .mint.opacity(0.26)],
                startPoint: .topLeading, endPoint: .bottomTrailing)
            Canvas { context, size in
                for i in 0..<32 {
                    let t = CGFloat(i) / 31
                    var p = Path()
                    p.move(to: CGPoint(x: 0, y: size.height * (0.24 + 0.56 * t)))
                    p.addCurve(
                        to: CGPoint(x: size.width, y: size.height * (0.87 - 0.62 * t)),
                        control1: CGPoint(x: 0.33 * size.width, y: -0.1 * size.height),
                        control2: CGPoint(x: 0.62 * size.width, y: 1.18 * size.height))
                    context.stroke(p, with: .color(.ocean.opacity(0.14)), lineWidth: 0.8)
                }
            }
        }.ignoresSafeArea()
    }
}
