import PhoneAnswers
import UIKit

/// How a long request is read to its end in an opened notification.
enum Way {
    case scroll
    /// Next and Back, for where iOS keeps the scrolling for itself.
    case pages
}

/// The gateway's text, whole, in a box of limited height. It says where the
/// reader is, and nothing else here knows how the text is moved.
final class RequestText: UIView, UITextViewDelegate {
    /// Called when what is on the screen may have changed.
    var moved: () -> Void = {}

    private let way: Way
    private let text: UITextView
    /// Kept here: nothing else is sure to.
    private let storage = NSTextStorage()
    private let layout = NSLayoutManager()
    private let back = UIButton(type: .system)
    private let forward = UIButton(type: .system)
    private let pager = UIStackView()
    private var height: NSLayoutConstraint!
    private let tallest: CGFloat = 330
    private let font = UIFontMetrics(forTextStyle: .footnote)
        .scaledFont(for: .monospacedSystemFont(ofSize: 13, weight: .regular))

    init(way: Way) {
        self.way = way
        // TextKit 1, laid out whole: an estimated height could put the end of
        // the text where it is not. A label would not do: one this tall can
        // come out blank.
        let container = NSTextContainer(size: CGSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = true
        container.lineFragmentPadding = 0
        layout.allowsNonContiguousLayout = false
        layout.addTextContainer(container)
        storage.addLayoutManager(layout)
        text = UITextView(frame: .zero, textContainer: container)
        super.init(frame: .zero)

        text.isEditable = false
        text.isSelectable = false
        text.backgroundColor = .clear
        text.textContainerInset = .zero
        text.contentInsetAdjustmentBehavior = .never
        text.alwaysBounceVertical = false
        text.delegate = self
        text.panGestureRecognizer.isEnabled = way == .scroll

        back.setTitle("Back", for: .normal)
        forward.setTitle("Next", for: .normal)
        back.addAction(UIAction { [weak self] _ in self?.turn(-1) }, for: .touchUpInside)
        forward.addAction(UIAction { [weak self] _ in self?.turn(1) }, for: .touchUpInside)
        pager.addArrangedSubview(back)
        pager.addArrangedSubview(forward)
        pager.distribution = .fillEqually

        let all = UIStackView(arrangedSubviews: [text, pager])
        all.axis = .vertical
        addSubview(all)
        all.translatesAutoresizingMaskIntoConstraints = false
        // Less than wanted if iOS gives the view less height.
        height = text.heightAnchor.constraint(equalToConstant: 0)
        height.priority = .defaultHigh
        NSLayoutConstraint.activate([
            all.topAnchor.constraint(equalTo: topAnchor),
            all.bottomAnchor.constraint(equalTo: bottomAnchor),
            all.leadingAnchor.constraint(equalTo: leadingAnchor),
            all.trailingAnchor.constraint(equalTo: trailingAnchor),
            pager.heightAnchor.constraint(equalToConstant: 44),
            height,
        ])
        pager.isHidden = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("made in code only") }

    func show(_ request: String) {
        let whole = NSMutableAttributedString()
        let column = ("0" as NSString).size(withAttributes: [.font: font]).width
        let all = lines(of: request)
        for (i, line) in all.enumerated() {
            let p = NSMutableParagraphStyle()
            p.headIndent = CGFloat(line.hang) * column
            p.lineBreakMode = .byWordWrapping
            // As the gateway ordered it, whatever letters it has.
            p.alignment = .left
            p.baseWritingDirection = .leftToRight
            whole.append(NSAttributedString(
                string: line.text + (i == all.count - 1 ? "" : "\n"),
                attributes: [.font: font, .foregroundColor: UIColor.label, .paragraphStyle: p]))
        }
        text.textStorage.setAttributedString(whole)
        text.contentOffset = .zero
        setNeedsLayout()
    }

    /// Where the reader is, counting only what is really on the screen: iOS
    /// can show less of the view than it asked for.
    var box: TextBox {
        guard let window = text.window else { return TextBox(top: 0, visible: 0, end: 0) }
        var seen = text.convert(text.bounds, to: window)
        var above: UIView? = text.superview
        while let v = above {
            seen = seen.intersection(v.convert(v.bounds, to: window))
            above = v.superview
        }
        return TextBox(
            top: text.contentOffset.y, visible: seen.isNull ? 0 : seen.height, end: end)
    }

    /// The bottom of the last line.
    private var end: CGFloat {
        guard text.bounds.width > 0 else { return 0 }
        layout.ensureLayout(for: text.textContainer)
        return layout.usedRect(for: text.textContainer).maxY
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let wanted = min(end.rounded(.up), tallest)
        if abs(height.constant - wanted) > 0.5 { height.constant = wanted }
        let short = way == .scroll || end <= tallest
        if pager.isHidden != short { pager.isHidden = short }
        moved()
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) { moved() }

    private func turn(_ way: Double) {
        let box = self.box
        text.contentOffset.y = box.page(way, line: font.lineHeight)
        text.flashScrollIndicators()
        moved()
    }
}
