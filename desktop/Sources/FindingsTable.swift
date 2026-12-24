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

@MainActor
func copyToClipboard(_ value: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(value, forType: .string)
}

// AppKit's row diff measures every insertion and moves rows individually on a full reorder.
// A fixed-height data source reloads just the visible cells, even for a six-figure report.
struct FindingsTable: NSViewRepresentable {
    let rows: [Row]
    let revision: UUID
    @Binding var selection: Int?
    @Binding var order: [KeyPathComparator<Row>]
    let inspect: () -> Void

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = true
        scroll.documentView = makeTable()
        return scroll
    }

    func makeTable() -> NativeTable {
        let table = NativeTable()
        table.style = .plain
        table.autoresizingMask = [.width]
        table.rowHeight = 22
        table.usesAlternatingRowBackgroundColors = true
        table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
        table.allowsColumnReordering = false
        for (index, spec) in [
            ("Severity", 90, 90), ("Rule", 110, 140), ("URL or path", 160, 250), ("Evidence", 100, 145),
        ].enumerated() {
            let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier(spec.0))
            column.title = spec.0
            column.minWidth = CGFloat(spec.1)
            column.width = CGFloat(spec.2)
            if index == 0 { column.maxWidth = column.width }
            column.sortDescriptorPrototype = NSSortDescriptor(key: spec.0, ascending: true)
            table.addTableColumn(column)
        }
        table.sortDescriptors = [NSSortDescriptor(key: "Severity", ascending: true)]
        table.dataSource = table
        table.delegate = table
        table.target = table
        table.doubleAction = #selector(NativeTable.inspect)
        return table
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        (scroll.documentView as? NativeTable)?.apply(self)
    }

    final class NativeTable: NSTableView, NSTableViewDataSource, NSTableViewDelegate {
        private var model: FindingsTable?
        private var updating = false

        func apply(_ next: FindingsTable) {
            let changed = model?.revision != next.revision
            updating = true
            defer { updating = false }
            model = next
            if changed { reloadData() }
            let selection = next.selection
            let index = next.rows.firstIndex { $0.id == selection } ?? -1
            if selectedRow != index {
                if index < 0 {
                    deselectAll(nil)
                } else {
                    selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
                }
            }
        }

        func numberOfRows(in tableView: NSTableView) -> Int { model?.rows.count ?? 0 }

        func tableViewSelectionDidChange(_ notification: Notification) {
            guard !updating, let model else { return }
            model.selection = model.rows.indices.contains(selectedRow) ? model.rows[selectedRow].id : nil
        }

        func tableView(_ tableView: NSTableView, sortDescriptorsDidChange old: [NSSortDescriptor]) {
            guard let descriptor = sortDescriptors.first,
                let index = tableColumns.firstIndex(where: {
                    $0.identifier.rawValue == descriptor.key
                })
            else { return }
            var order = Query.defaultOrder
            var primary = order.remove(at: index)
            primary.order = descriptor.ascending ? .forward : .reverse
            model?.order = [primary] + order
        }

        func tableView(_ tableView: NSTableView, viewFor column: NSTableColumn?, row index: Int) -> NSView? {
            guard let model, let column, model.rows.indices.contains(index) else { return nil }
            let row = model.rows[index]
            let cell =
                makeView(withIdentifier: column.identifier, owner: self) as? NSTableCellView ?? makeCell(column)
            switch column.identifier.rawValue {
            case "Severity":
                let level = row.finding.severity
                cell.imageView?.image = NSImage(systemSymbolName: level.symbol, accessibilityDescription: nil)
                cell.imageView?.contentTintColor = NSColor(level.color)
                cell.textField?.stringValue = level.label
            case "Rule": cell.textField?.stringValue = row.rule
            case "URL or path": cell.textField?.stringValue = row.url
            default: cell.textField?.stringValue = row.evidence
            }
            return cell
        }

        private func makeCell(_ column: NSTableColumn) -> NSTableCellView {
            let cell = NSTableCellView(frame: NSRect(x: 0, y: 0, width: column.width, height: rowHeight))
            cell.identifier = column.identifier
            let label = NSTextField(labelWithString: "")
            label.font = .systemFont(ofSize: 12)
            label.lineBreakMode = column.title == "URL or path" ? .byTruncatingMiddle : .byTruncatingTail
            label.maximumNumberOfLines = 1
            var inset: CGFloat = 0
            if column.title == "Severity" {
                let image = NSImageView(frame: NSRect(x: 0, y: 3, width: 16, height: 16))
                cell.addSubview(image)
                cell.imageView = image
                inset = 22
            }
            label.frame = NSRect(x: inset, y: 2, width: column.width - inset, height: 18)
            label.autoresizingMask = [.width]
            cell.addSubview(label)
            cell.textField = label
            return cell
        }

        @objc func inspect() {
            if clickedRow >= 0 { model?.inspect() }
        }

        override func menu(for event: NSEvent) -> NSMenu? {
            let index = row(at: convert(event.locationInWindow, from: nil))
            guard let model, model.rows.indices.contains(index) else { return nil }
            let item = model.rows[index]
            let menu = NSMenu()
            func add(_ title: String, _ value: String, _ action: Selector) {
                let button = menu.addItem(withTitle: title, action: action, keyEquivalent: "")
                button.target = self
                button.representedObject = value
            }
            add("Copy URL or path", item.url, #selector(copyText))
            add("Copy evidence", item.evidence, #selector(copyText))
            if webURL(item.url) != nil { add("Open in browser", item.url, #selector(openURL)) }
            return menu
        }

        @objc private func copyText(_ sender: NSMenuItem) {
            if let value = sender.representedObject as? String { copyToClipboard(value) }
        }

        @objc private func openURL(_ sender: NSMenuItem) {
            if let value = sender.representedObject as? String, let url = webURL(value) {
                NSWorkspace.shared.open(url)
            }
        }
    }
}
