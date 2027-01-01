//! A web page as the text an agent reads: no markup, no scripts, no menus.
//! Headings, lists, table rows and links keep a plain mark, as in Markdown. Of a
//! page that marks its main content, that is what is read.
//!
//! Nothing here runs or loads anything. The tokenizer is html5ever's, so the
//! text is split from the markup where a browser would split it.
//!
//! **A page may be made to be slow.** What is done here takes time in
//! proportion to the page. The tokenizer's does not always: it compares each
//! attribute of a tag with every one before it. So it is given the page a
//! little at a time, and stops when nobody waits for the text any more.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use url::Url;

use super::address::URL_MAX;

/// Elements whose content is not part of what a reader sees as the page.
const LEFT_OUT: &[&str] = &[
    "button", "canvas", "iframe", "nav", "noembed", "noframes", "noscript", "object", "script",
    "select", "style", "svg", "template",
];

/// Elements that start on a line of their own, with a blank one before.
const PARAGRAPHS: &[&str] = &[
    "article",
    "aside",
    "blockquote",
    "dl",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "main",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];

/// Elements that start on a line of their own.
const LINES: &[&str] = &[
    "dd",
    "details",
    "div",
    "dt",
    "figcaption",
    "li",
    "summary",
    "tr",
];

/// The longest address shown for a link, in bytes. A longer one is mostly
/// tracking, and the link keeps its text.
const LINK_MAX: usize = 300;

/// Past this much text, in bytes, links do not show their addresses. One can
/// be far longer than what the page says of it, so they could fill the memory.
const LINKED_MAX: usize = 4 << 20;

/// How much of a page the tokenizer is given at a time, in bytes.
const AT_A_TIME: usize = 4 << 10;

/// The text of the HTML document `html`, which was read from `url`. Empty if
/// it has none of its own, as when its scripts would fill it in. Once `stop` is
/// set it ends soon, with only a part.
pub(crate) fn of_html(html: &str, url: &Url, stop: &AtomicBool) -> String {
    let sink = Sink(RefCell::new(Page {
        base: url.clone(),
        url: url.clone(),
        title: String::new(),
        in_title: false,
        text: String::new(),
        left_out: None,
        preformatted: 0,
        link: None,
        main: None,
    }));
    let tokenizer = Tokenizer::new(sink, TokenizerOpts::default());
    let input = BufferQueue::default();
    let mut rest = html;
    while !rest.is_empty() && !stop.load(Ordering::Relaxed) {
        let (now, later) = rest.split_at(rest.floor_char_boundary(AT_A_TIME));
        input.push_back(StrTendril::from(now));
        // It stops before the end only for a script that is to run. None is.
        let _done = tokenizer.feed(&input);
        rest = later;
    }
    tokenizer.end();
    let mut page = tokenizer.sink.0.into_inner();
    page.end_link();
    let title = page.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let main = page.main.and_then(|(from, to)| page.text.get(from..to?));
    let main = main.map(str::trim).filter(|main| !main.is_empty());
    let text = main.unwrap_or(page.text.trim());
    if title.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    format!("Title: {title}\n\n{text}")
}

/// An element that is being left out, and how many of its kind are open.
struct LeftOut {
    name: String,
    open: usize,
}

struct Page {
    /// What a link's address is relative to.
    base: Url,
    /// The page's own address.
    url: Url,
    title: String,
    in_title: bool,
    text: String,
    left_out: Option<LeftOut>,
    /// How many `pre` elements are open.
    preformatted: usize,
    /// Where in `text` the open link begins, and where it leads.
    link: Option<(usize, String)>,
    /// Where in `text` the main content begins, and ends.
    main: Option<(usize, Option<usize>)>,
}

impl Page {
    /// Starts a new line, after `blank` empty ones, unless the text is at one.
    fn line(&mut self, blank: usize) {
        let kept = self.text.trim_end_matches([' ', '\t']).len();
        self.text.truncate(kept);
        if self.text.is_empty() {
            return;
        }
        // No more than matter: there may be very many, and a tag for each.
        let last = self.text.bytes().rev().take(blank + 1);
        let have = last.take_while(|b| *b == b'\n').count();
        for _ in have..=blank {
            self.text.push('\n');
        }
    }

    fn characters(&mut self, characters: &str) {
        if self.in_title {
            self.title.push_str(characters);
        } else if self.left_out.is_some() {
            // Not part of the page.
        } else if self.preformatted > 0 {
            self.text.push_str(characters);
        } else {
            for c in characters.chars() {
                let begins = |(start, _): &(usize, String)| self.text.len() == start + 1;
                if !c.is_whitespace() {
                    self.text.push(c);
                } else if !self.text.is_empty()
                    && !self.text.ends_with([' ', '\n'])
                    && !self.link.as_ref().is_some_and(begins)
                {
                    self.text.push(' ');
                }
            }
        }
    }

    /// Ends the open link, if there is one. One with no text is dropped.
    fn end_link(&mut self) {
        let Some((start, to)) = self.link.take() else {
            return;
        };
        let shown = self.text.get(start + 1..).unwrap_or("");
        if shown.trim().is_empty() {
            self.text.truncate(start);
            return;
        }
        let kept = self.text.trim_end().len();
        let spaced = kept < self.text.len();
        self.text.truncate(kept);
        self.text.push_str(&format!("]({to})"));
        if spaced {
            self.text.push(' ');
        }
    }

    fn begin_link(&mut self, tag: &Tag) {
        self.end_link();
        if self.text.len() > LINKED_MAX {
            return;
        }
        let Some(Ok(to)) = attribute(tag, "href").map(|href| self.base.join(href)) else {
            return;
        };
        // One to a place on this page says nothing: all of it is read.
        let mut page = to.clone();
        page.set_fragment(None);
        if !matches!(to.scheme(), "http" | "https") || page == self.url {
            return;
        }
        if to.as_str().len() <= LINK_MAX {
            self.link = Some((self.text.len(), to.into()));
            self.text.push('[');
        }
    }

    /// Whether `tag` is part of what is left out.
    fn leaves_out(&mut self, tag: &Tag) -> bool {
        let name: &str = &tag.name;
        let start = tag.kind == TagKind::StartTag;
        let Some(out) = &mut self.left_out else {
            let begins = start && !tag.self_closing && LEFT_OUT.contains(&name);
            if begins {
                let name = name.to_owned();
                self.left_out = Some(LeftOut { name, open: 1 });
            }
            return begins;
        };
        if out.name == name && !tag.self_closing {
            out.open = if start { out.open + 1 } else { out.open - 1 };
        }
        // A menu that is never closed does not hide the page.
        let unclosed = out.name == "nav" && name == "main" && start;
        if out.open == 0 || unclosed {
            self.left_out = None;
        }
        !unclosed
    }

    fn tag(&mut self, tag: &Tag) {
        let name: &str = &tag.name;
        let start = tag.kind == TagKind::StartTag;
        if name == "title" {
            // Only the first is the page's. A drawing has titles too.
            self.in_title = start && self.title.is_empty() && self.left_out.is_none();
            return;
        }
        if self.leaves_out(tag) {
            return;
        }
        if PARAGRAPHS.contains(&name) {
            self.line(1);
        } else if LINES.contains(&name) {
            self.line(0);
        }
        match name {
            "a" if start => self.begin_link(tag),
            "a" => self.end_link(),
            "pre" if start => self.preformatted += 1,
            "pre" => self.preformatted = self.preformatted.saturating_sub(1),
            "main" if start && self.main.is_none() => self.main = Some((self.text.len(), None)),
            "main" if !start => {
                if let Some((_, end @ None)) = &mut self.main {
                    *end = Some(self.text.len());
                }
            }
            "br" => self.text.push('\n'),
            "li" if start => self.text.push_str("- "),
            "td" | "th" if start && !self.text.is_empty() && !self.text.ends_with('\n') => {
                self.characters(" ");
                self.text.push_str("| ");
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if start => {
                let level = usize::from(name.as_bytes()[1] - b'0');
                self.text.push_str(&"#".repeat(level));
                self.text.push(' ');
            }
            "base" if start => {
                // Every link's address is made from it, so it is not long.
                let href = attribute(tag, "href").filter(|href| href.len() <= URL_MAX);
                if let Some(Ok(base)) = href.map(|href| self.url.join(href)) {
                    self.base = base;
                }
            }
            _ => {}
        }
    }
}

fn attribute<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|a| &*a.name.local == name)
        .map(|a| &*a.value)
}

struct Sink(RefCell<Page>);

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut page = self.0.borrow_mut();
        match token {
            Token::CharacterTokens(characters) => page.characters(&characters),
            Token::TagToken(tag) => {
                page.tag(&tag);
                if tag.kind == TagKind::StartTag {
                    // What a browser does not read as markup.
                    return match &*tag.name {
                        "script" => TokenSinkResult::RawData(RawKind::ScriptData),
                        "style" | "iframe" | "noembed" | "noframes" | "xmp" => {
                            TokenSinkResult::RawData(RawKind::Rawtext)
                        }
                        "title" | "textarea" => TokenSinkResult::RawData(RawKind::Rcdata),
                        _ => TokenSinkResult::Continue,
                    };
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(html: &str) -> String {
        let url = Url::parse("https://docs.example.com/guide/start").expect("a URL");
        of_html(html, &url, &AtomicBool::new(false))
    }

    /// Each of these takes minutes, or all the memory, if what is done for one
    /// tag depends on the tags before it.
    #[test]
    fn a_page_made_to_be_slow_or_to_grow_is_read_all_the_same() {
        let many = |part: &str, bytes: usize| part.repeat(bytes / part.len());
        let (half, whole) = (1 << 20, 2 << 20);

        let breaks = format!("a{}{}b", many("<br>", half), many("<p>", half));
        let got = text(&breaks);
        assert!(got.starts_with("a\n") && got.ends_with("\nb"));
        let lines = format!("<pre>a{}</pre>{}b", many("\n", half), many("<p>", half));
        assert!(text(&lines).ends_with("\nb"));

        let base = format!("<base href='/{}/'>", "x".repeat(250));
        let links = text(&(base + &many("<a href=y>z</a>", whole)));
        assert!(
            links.contains("x/y)"),
            "the first ones show their addresses"
        );
        assert!(links.len() < LINKED_MAX + whole, "{}", links.len());

        let base = format!("<base href='/{}/'>", "x".repeat(half));
        let links = text(&(base + &many("<a href=y>z</a>", half)));
        assert!(links.starts_with("[z](https://docs.example.com/guide/y)"));
    }

    #[test]
    fn it_ends_when_nobody_waits() {
        let url = Url::parse("https://docs.example.com/").expect("a URL");
        assert_eq!(of_html("<p>text", &url, &AtomicBool::new(true)), "");
    }

    /// What lies across two of the parts the tokenizer is given is read whole.
    #[test]
    fn a_page_reads_the_same_wherever_it_is_split() {
        let piece = "<p class='a'>\u{20ac}uro &amp; <a href=/b>b</a><script>x</script>";
        for before in 0..piece.len() {
            let filler = "x".repeat(AT_A_TIME - before);
            let got = text(&format!("{filler}{piece}"));
            let expected = format!("{filler}\n\n\u{20ac}uro & [b](https://docs.example.com/b)");
            assert!(got == expected, "{before}: {}", &got[filler.len()..]);
        }
    }

    #[test]
    fn a_page_is_read_without_its_markup_scripts_and_menus() {
        let html = "<!doctype html><html><head><title>The\n guide &amp; more</title>\
            <style>p { color: red }</style>\
            <script>if (a < b) { document.write('<p>no') }</script>\
            </head><body><nav><ul><li><a href=/>Home</a></ul><nav>x</nav>menu</nav>\
            <svg><title>icon</title><text>drawn</text></svg>\
            <h1>Start  here</h1>\n\n<p>One &lt;two&gt;\n   three<br>four.</p>\
            <ul><li>First<li><b>Second</b> item</ul>\
            <table><tr><th>Name<th>Size<tr><td>a<td>1</table>\
            <pre>fn main() {\n    run();\n}</pre><noscript>Turn scripts on</noscript>\
            <p>End</body></html>";
        assert_eq!(
            text(html),
            "Title: The guide & more\n\n# Start here\n\nOne <two> three\nfour.\n\n- First\n\
             - Second item\n\nName | Size\na | 1\n\nfn main() {\n    run();\n}\n\nEnd"
        );
    }

    #[test]
    fn links_are_whole_addresses() {
        let long = format!("<a href='/{}'>long</a>", "x".repeat(LINK_MAX));
        for (html, shown) in [
            (
                "See <a href='next'>\n the next </a>page",
                "See [the next](https://docs.example.com/guide/next) page",
            ),
            (
                "<a href='//other.org/a?b=1&amp;c#d'>x</a>",
                "[x](https://other.org/a?b=1&c#d)",
            ),
            // Nothing to follow.
            ("<a href='#top'>up</a>", "up"),
            ("<a href='start#top'>up</a>", "up"),
            ("<a href='javascript:run()'>run</a>", "run"),
            ("<a href='mailto:a@b'>write</a>", "write"),
            ("<a name=x>here</a>", "here"),
            ("a<a href=/b><svg></svg></a>c", "ac"),
            (&long, "long"),
            // Not closed.
            (
                "<a href=/b>one<a href=/c>two",
                "[one](https://docs.example.com/b)[two](https://docs.example.com/c)",
            ),
            (
                "<base href=https://cdn.org/x/><a href=y>z</a>",
                "[z](https://cdn.org/x/y)",
            ),
        ] {
            assert_eq!(text(html), shown, "{html}");
        }
    }

    #[test]
    fn a_page_that_only_scripts_fill_has_no_text() {
        let html = "<title>App</title><div id=root></div><script src=app.js></script>\
                    <noscript>Turn scripts on</noscript>";
        assert_eq!(text(html), "");
    }

    #[test]
    fn the_main_content_is_read_where_a_page_marks_it() {
        let page = "<title>T</title><div>Skip to content</div><header>Site</header>\
                    <main><nav>menu</nav><h1>A</h1>text</main><footer>Terms</footer>";
        assert_eq!(text(page), "Title: T\n\n# A\n\ntext");
        // One that is empty, or never ends, hides nothing.
        assert_eq!(text("a<main> <b></b></main>b"), "a\n\nb");
        assert_eq!(text("a<main>b"), "a\n\nb");
    }

    /// What is never closed, or closed twice, does not hide the rest.
    #[test]
    fn broken_markup_is_read_as_far_as_it_goes() {
        assert_eq!(text("<nav><a href=/>Home<main><p>Text"), "Text");
        assert_eq!(text("</nav></pre></a></svg>Text"), "Text");
        assert_eq!(text("<p>Text<!-- never closed"), "Text");
        assert_eq!(text(&"<div>".repeat(100_000)), "");
    }
}
