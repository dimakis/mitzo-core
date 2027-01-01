import PhoneAnswers
import SwiftUI
import WatchKit

struct ApprovalView: View {
    @ObservedObject var model: ApprovalModel

    var body: some View {
        switch model.state {
        case .getting: Text("Getting the whole request…")
        case .words(let words): Text(words)
        case .request(let request, let changed):
            VStack(spacing: 4) {
                RequestText(request: request, changed: changed) { model.look(at: $0) }
                    .id(request.digest)
                // Its place stays, so that nothing moves as Approve appears.
                Text("Go to the end to approve")
                    .font(.footnote).foregroundStyle(.secondary)
                    .opacity(model.reading.endSeen ? 0 : 1)
                    .accessibilityHidden(model.reading.endSeen)
            }
        }
    }
}

/// The whole request in a box that is never taller than what the screen shows
/// at once, so that the end of the text in the box is the end on the screen.
/// It scrolls, and Next and Back do the same where the notification keeps the
/// scrolling for itself.
private struct RequestText: View {
    let request: ApprovalRequest
    let changed: Bool
    let moved: (TextBox) -> Void

    private let all: [TextRow]
    private let font = UIFontMetrics(forTextStyle: .footnote)
        .scaledFont(for: .monospacedSystemFont(ofSize: 12, weight: .regular))
    private let tallest = WKInterfaceDevice.current().screenBounds.height * 0.55

    @State private var place = ScrollPosition(edge: .top)
    @State private var box = TextBox(top: 0, visible: 0, end: 0)
    /// The rows are made as they are reached, and the height of those to come
    /// is a guess: only with the last one made is the end where it seems.
    @State private var lastMade = false

    init(request: ApprovalRequest, changed: Bool, moved: @escaping (TextBox) -> Void) {
        self.request = request
        self.changed = changed
        self.moved = moved
        all = rows(of: request.text)
    }

    var body: some View {
        let column = ("0" as NSString).size(withAttributes: [.font: font]).width
        let short = lastMade && box.end <= tallest
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if changed {
                    Text("The request has changed. Nothing was decided. This is the new one.").padding(.bottom, 4)
                }
                Text(verbatim: request.title).font(.headline)
                Text(verbatim: request.chat).font(.footnote).foregroundStyle(.secondary).padding(.bottom, 4)
                ForEach(all.indices, id: \.self) { i in
                    Row(row: all[i], font: Font(font as CTFont), column: column)
                }
                Text(expiry(request.expiresAt))
                    .font(.footnote).foregroundStyle(.secondary).padding(.top, 4)
                    .onAppear { lastMade = true }
            }
        }
        .scrollPosition($place)
        .onScrollGeometryChange(for: TextBox.self) { g in
            TextBox(top: g.contentOffset.y + g.contentInsets.top, visible: g.containerSize.height,
                    end: g.contentSize.height)
        } action: { _, now in
            box = now
            look()
        }
        .onChange(of: lastMade) { look() }
        .frame(height: short ? box.end : tallest)
        if !short {
            HStack {
                Button("Back") { turn(-1) }.disabled(box.top <= 1)
                Button("Next") { turn(1) }.disabled(lastMade && box.showsEnd)
            }
        }
    }

    private func look() {
        if lastMade { moved(box) }
    }

    private func turn(_ way: Double) {
        place.scrollTo(y: box.page(way, line: font.lineHeight))
    }
}

private struct Row: View {
    let row: TextRow
    let font: Font
    let column: CGFloat

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 0) {
            Text(verbatim: row.start)
                .fixedSize()
                .frame(width: CGFloat(row.hang) * column, alignment: .leading)
            // An empty line keeps its height.
            Text(verbatim: row.rest.isEmpty ? " " : row.rest)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(font)
        // As the gateway ordered it, whatever letters it has.
        .environment(\.layoutDirection, .leftToRight)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: row.start + row.rest))
    }
}
