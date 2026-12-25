Fixture failures in the working tree at 22:25:
1 writer fixture(s) failed for format "markua":
  FAIL: Text without markup is written as is (fixtures/writers/markua/paragraph)
1 fixture(s) failed for format "ansi":
  FAIL: XTPUSHSGR with parameters: XTPOPSGR restores only the attributes they list, here bold but not italic (fixtures/ansi/rare-push-sgr-partial)
    - at /0/2: node not found (path out of bounds)
    - at /0/4: node not found (path out of bounds)
    - at /0/4/0: node not found (path out of bounds)
1 writer fixture(s) failed for format "muse":
  FAIL: Code block emits with <example>/</example> delimiters (fixtures/writers/muse/code-block)
1 fixture(s) failed for format "man":
  FAIL: With the control character ', .br and .sp don't break the line (fixtures/man/no-break-control)
    - at /0/1: node not found (path out of bounds)
    - at /0/4: node not found (path out of bounds)
2 fixture(s) failed for format "gfm":
  FAIL: Angle bracket autolinks become link nodes (fixtures/gfm/autolink)
    - at /1/1: prop "url": expected "user@example.com", got String("mailto:user@example.com")
  FAIL: Front matter, math and definition lists are not GFM: the first is a thematic break and a setext heading, the others are text (fixtures/gfm/rare-not-gfm)
    - at /0: kind: expected "horizontal_rule", got "paragraph"
    - at /1: kind: expected "heading", got "definition_list"
    - at /1: prop "level": expected 2, but prop is absent
    - at /1/0: kind: expected "text", got "definition_term"
    - at /1/0: prop "content": expected "title: a", but prop is absent
    - at /2: node not found (path out of bounds)
    - at /2/0: node not found (path out of bounds)
    - at /3: node not found (path out of bounds)
    - at /3/1: node not found (path out of bounds)
    - at /3/2: node not found (path out of bounds)
1 fixture(s) failed for format "muse":
  FAIL: URL: makes an image target a link (fixtures/muse/link-to-image)
    - at /0/0: kind: expected "link", got "image"
    - at /0/0: prop "url": expected "a.png", got String("URL:a.png")
1 fixture(s) failed for format "textile":
  FAIL: A | within a link, comment or image doesn't end the cell (fixtures/textile/table-pipe-in-link)
    - at /0/0: children_count: expected 2, got 3
    - at /0/0/0/0: kind: expected "link", got "text"
    - at /0/0/0/0: prop "url": expected "http://x.org", but prop is absent
1 writer fixture(s) failed for format "typst":
  FAIL: Image emits as #image("url") function syntax (fixtures/writers/typst/image)
1 fixture(s) failed for format "tei":
  FAIL: gloss/term/def becomes definition_list with term and desc (fixtures/tei/definition-list)
    - at /0/1: kind: expected "definition_desc", got "text"
1 fixture(s) failed for format "vimwiki":
  FAIL: A multi-line comment starts and ends within lines; the text after it is a line of its own (fixtures/vimwiki/comment-multiline)
    - at /0/0: prop "content": expected "shown ", got String("shown")
37 fixture(s) failed for format "epub":
  FAIL: EPUB chapter with unclosed tag is recovered by the HTML parser (fixtures/epub/adv-invalid-xhtml)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /1/0: prop "content": expected "Unclosed tag ", got String("Valid paragraph.")
    - at /1/1: node not found (path out of bounds)
    - at /1/1/0: node not found (path out of bounds)
    - at /2: kind: expected "emphasis", got "paragraph"
  FAIL: EPUB blockquote mapped to blockquote node (fixtures/epub/blockquote)
    - at /0: kind: expected "blockquote", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/0/0: node not found (path out of bounds)
  FAIL: EPUB code block (pre>code) mapped to code_block node (fixtures/epub/code-block)
    - at /0: kind: expected "code_block", got "raw_inline"
    - at /0: prop "content": expected "fn main() {\n    println!(\"hello\");\n}", got String("<!--?xml version=\"1.0\" encoding=\"UTF-8\"?-->")
  FAIL: EPUB cross-document link (href to another spine item) parsed as link node (fixtures/epub/cross-document-link)
    - at /1: kind: expected "heading", got "raw_inline"
    - at /1: prop "level": expected 1, but prop is absent
    - at /1/0: node not found (path out of bounds)
    - at /2: kind: expected "paragraph", got "heading"
    - at /2/0: prop "content": expected "First chapter content.", got String("Chapter 1")
    - at /3: kind: expected "heading", got "paragraph"
    - at /3: prop "level": expected 1, but prop is absent
    - at /3/0: prop "content": expected "ch2", got String("First chapter content.")
    - at /4/0: prop "content": expected "Chapter 2", got String("ch2")
    - at /5: kind: expected "paragraph", got "raw_inline"
    - at /5/0: node not found (path out of bounds)
    - at /5/1: node not found (path out of bounds)
    - at /5/1/0: node not found (path out of bounds)
    - at /5/2: node not found (path out of bounds)
  FAIL: EPUB definition list (dl/dt/dd) mapped to definition_list nodes (fixtures/epub/definition-list)
    - at /0: kind: expected "definition_list", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
    - at /0/2/0: node not found (path out of bounds)
    - at /0/3: node not found (path out of bounds)
    - at /0/3/0: node not found (path out of bounds)
  FAIL: EPUB em element mapped to emphasis node (fixtures/epub/emphasis)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB2 OPF 2.0 document parsed successfully (no nav doc required) (fixtures/epub/epub2-compat)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
  FAIL: EPUB figure with figcaption mapped to figure node (fixtures/epub/figure-with-caption)
    - at /0: kind: expected "figure", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
  FAIL: EPUB heading h1 mapped to heading node with level 1 (fixtures/epub/heading)
    - at /0: kind: expected "heading", got "raw_inline"
    - at /0: prop "level": expected 1, but prop is absent
    - at /0/0: node not found (path out of bounds)
    - at /1: kind: expected "paragraph", got "heading"
    - at /1/0: prop "content": expected "Some text.", got String("Chapter One")
  FAIL: EPUB headings h1-h6 mapped to heading nodes with levels 1-6 (fixtures/epub/heading-levels)
    - at /0: kind: expected "heading", got "raw_inline"
    - at /0: prop "level": expected 1, but prop is absent
    - at /0/0: node not found (path out of bounds)
    - at /1: prop "level": expected 2, got Int(1)
    - at /1/0: prop "content": expected "H2", got String("H1")
    - at /2: prop "level": expected 3, got Int(2)
    - at /2/0: prop "content": expected "H3", got String("H2")
    - at /3: prop "level": expected 4, got Int(3)
    - at /3/0: prop "content": expected "H4", got String("H3")
    - at /4: prop "level": expected 5, got Int(4)
    - at /4/0: prop "content": expected "H5", got String("H4")
    - at /5: prop "level": expected 6, got Int(5)
    - at /5/0: prop "content": expected "H6", got String("H5")
  FAIL: EPUB hr mapped to horizontal_rule node (fixtures/epub/horizontal-rule)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /1: kind: expected "horizontal_rule", got "paragraph"
    - at /2: kind: expected "paragraph", got "horizontal_rule"
    - at /2/0: node not found (path out of bounds)
  FAIL: EPUB inline code element mapped to code node (fixtures/epub/inline-code)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB br element mapped to line_break node (fixtures/epub/line-break)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB anchor with href mapped to link node with url property (fixtures/epub/link)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB metadata (title, author, language, publisher) extracted to document properties (fixtures/epub/metadata)
    - at /0: kind: expected "paragraph", got "raw_inline"
  FAIL: EPUB extended metadata: publisher, description, date, subject extracted (fixtures/epub/metadata-extended)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
  FAIL: EPUB metadata: title, author, language extracted to document properties (fixtures/epub/metadata-full)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
  FAIL: EPUB chapter with heading, paragraph with inline formatting, list, and blockquote (fixtures/epub/mixed-content)
    - at /0: kind: expected "heading", got "raw_inline"
    - at /0: prop "level": expected 1, but prop is absent
    - at /0/0: node not found (path out of bounds)
    - at /1: kind: expected "paragraph", got "heading"
    - at /1/0: prop "content": expected "A paragraph with ", got String("Chapter")
    - at /1/1: node not found (path out of bounds)
    - at /1/1/0: node not found (path out of bounds)
    - at /1/2: node not found (path out of bounds)
    - at /1/3: node not found (path out of bounds)
    - at /1/3/0: node not found (path out of bounds)
    - at /1/4: node not found (path out of bounds)
    - at /2: kind: expected "list", got "paragraph"
    - at /2: prop "ordered": expected false, but prop is absent
    - at /2/0: kind: expected "list_item", got "text"
    - at /2/0/0: node not found (path out of bounds)
    - at /2/1: kind: expected "list_item", got "emphasis"
    - at /2/1/0: prop "content": expected "Item two", got String("emphasis")
    - at /3: kind: expected "blockquote", got "list"
    - at /3/0: kind: expected "paragraph", got "list_item"
    - at /3/0/0: prop "content": expected "A blockquote.", got String("Item one")
  FAIL: Multi-chapter EPUB generates heading nodes for each chapter title (fixtures/epub/multi-chapter)
    - at /1: kind: expected "paragraph", got "raw_inline"
    - at /2: kind: expected "heading", got "paragraph"
    - at /3: kind: expected "paragraph", got "heading"
  FAIL: EPUB nested inline formatting: strong>em produces strong>emphasis nesting (fixtures/epub/nested-inline)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/1/0/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB nested list: list_item contains a child list (fixtures/epub/nested-list)
    - at /0: kind: expected "list", got "raw_inline"
    - at /0: prop "ordered": expected false, but prop is absent
    - at /0/0: node not found (path out of bounds)
    - at /0/0/0: node not found (path out of bounds)
    - at /0/0/1: node not found (path out of bounds)
    - at /0/0/1/0: node not found (path out of bounds)
    - at /0/0/1/0/0: node not found (path out of bounds)
    - at /0/0/1/1: node not found (path out of bounds)
    - at /0/0/1/1/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
  FAIL: EPUB ordered list mapped to list node with ordered=true (fixtures/epub/ordered-list)
    - at /0: kind: expected "list", got "raw_inline"
    - at /0: prop "ordered": expected true, but prop is absent
    - at /0/0: node not found (path out of bounds)
    - at /0/0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
    - at /0/2/0: node not found (path out of bounds)
  FAIL: EPUB paragraph with title metadata and body text (fixtures/epub/paragraph)
    - at /3: kind: expected "div", got "heading"
    - at /3/1: node not found (path out of bounds)
    - at /3/1/0: node not found (path out of bounds)
  FAIL: EPUB with 20 chapters all parsed without panic (fixtures/epub/path-many-chapters)
    - at /1: kind: expected "paragraph", got "raw_inline"
    - at /1/0: node not found (path out of bounds)
    - at /2: kind: expected "heading", got "paragraph"
    - at /2: prop "level": expected 1, but prop is absent
    - at /2/0: prop "content": expected "ch2", got String("Content of chapter 1.")
    - at /3: kind: expected "paragraph", got "heading"
    - at /3/0: prop "content": expected "Content of chapter 2.", got String("ch2")
    - at /4: kind: expected "heading", got "raw_inline"
    - at /4: prop "level": expected 1, but prop is absent
    - at /4/0: node not found (path out of bounds)
    - at /5/0: prop "content": expected "Content of chapter 3.", got String("Content of chapter 2.")
    - at /6/0: prop "content": expected "ch4", got String("ch3")
    - at /7: kind: expected "paragraph", got "raw_inline"
    - at /7/0: node not found (path out of bounds)
    - at /8: kind: expected "heading", got "paragraph"
    - at /8: prop "level": expected 1, but prop is absent
    - at /8/0: prop "content": expected "ch5", got String("Content of chapter 3.")
    - at /9: kind: expected "paragraph", got "heading"
    - at /9/0: prop "content": expected "Content of chapter 5.", got String("ch4")
    - at /10: kind: expected "heading", got "raw_inline"
    - at /10: prop "level": expected 1, but prop is absent
    - at /10/0: node not found (path out of bounds)
    - at /11/0: prop "content": expected "Content of chapter 6.", got String("Content of chapter 4.")
    - at /12/0: prop "content": expected "ch7", got String("ch5")
    - at /13: kind: expected "paragraph", got "raw_inline"
    - at /13/0: node not found (path out of bounds)
    - at /14: kind: expected "heading", got "paragraph"
    - at /14: prop "level": expected 1, but prop is absent
    - at /14/0: prop "content": expected "ch8", got String("Content of chapter 5.")
    - at /15: kind: expected "paragraph", got "heading"
    - at /15/0: prop "content": expected "Content of chapter 8.", got String("ch6")
    - at /16: kind: expected "heading", got "raw_inline"
    - at /16: prop "level": expected 1, but prop is absent
    - at /16/0: node not found (path out of bounds)
    - at /17/0: prop "content": expected "Content of chapter 9.", got String("Content of chapter 6.")
    - at /18/0: prop "content": expected "ch10", got String("ch7")
    - at /19: kind: expected "paragraph", got "raw_inline"
    - at /19/0: node not found (path out of bounds)
    - at /20: kind: expected "heading", got "paragraph"
    - at /20: prop "level": expected 1, but prop is absent
    - at /20/0: prop "content": expected "ch11", got String("Content of chapter 7.")
    - at /21: kind: expected "paragraph", got "heading"
    - at /21/0: prop "content": expected "Content of chapter 11.", got String("ch8")
    - at /22: kind: expected "heading", got "raw_inline"
    - at /22: prop "level": expected 1, but prop is absent
    - at /22/0: node not found (path out of bounds)
    - at /23/0: prop "content": expected "Content of chapter 12.", got String("Content of chapter 8.")
    - at /24/0: prop "content": expected "ch13", got String("ch9")
    - at /25: kind: expected "paragraph", got "raw_inline"
    - at /25/0: node not found (path out of bounds)
    - at /26: kind: expected "heading", got "paragraph"
    - at /26: prop "level": expected 1, but prop is absent
    - at /26/0: prop "content": expected "ch14", got String("Content of chapter 9.")
    - at /27: kind: expected "paragraph", got "heading"
    - at /27/0: prop "content": expected "Content of chapter 14.", got String("ch10")
    - at /28: kind: expected "heading", got "raw_inline"
    - at /28: prop "level": expected 1, but prop is absent
    - at /28/0: node not found (path out of bounds)
    - at /29/0: prop "content": expected "Content of chapter 15.", got String("Content of chapter 10.")
    - at /30/0: prop "content": expected "ch16", got String("ch11")
    - at /31: kind: expected "paragraph", got "raw_inline"
    - at /31/0: node not found (path out of bounds)
    - at /32: kind: expected "heading", got "paragraph"
    - at /32: prop "level": expected 1, but prop is absent
    - at /32/0: prop "content": expected "ch17", got String("Content of chapter 11.")
    - at /33: kind: expected "paragraph", got "heading"
    - at /33/0: prop "content": expected "Content of chapter 17.", got String("ch12")
    - at /34: kind: expected "heading", got "raw_inline"
    - at /34: prop "level": expected 1, but prop is absent
    - at /34/0: node not found (path out of bounds)
    - at /35/0: prop "content": expected "Content of chapter 18.", got String("Content of chapter 12.")
    - at /36/0: prop "content": expected "ch19", got String("ch13")
    - at /37: kind: expected "paragraph", got "raw_inline"
    - at /37/0: node not found (path out of bounds)
    - at /38: kind: expected "heading", got "paragraph"
    - at /38: prop "level": expected 1, but prop is absent
    - at /38/0: prop "content": expected "ch20", got String("Content of chapter 13.")
    - at /39: kind: expected "paragraph", got "heading"
    - at /39/0: prop "content": expected "Content of chapter 20.", got String("ch14")
  FAIL: Chapter with 50 paragraphs produces 50 paragraph nodes (fixtures/epub/path-many-paragraphs)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /1/0: prop "content": expected "Paragraph 2 with some text content here.", got String("Paragraph 1 with some text content here.")
    - at /2/0: prop "content": expected "Paragraph 3 with some text content here.", got String("Paragraph 2 with some text content here.")
    - at /3/0: prop "content": expected "Paragraph 4 with some text content here.", got String("Paragraph 3 with some text content here.")
    - at /4/0: prop "content": expected "Paragraph 5 with some text content here.", got String("Paragraph 4 with some text content here.")
    - at /5/0: prop "content": expected "Paragraph 6 with some text content here.", got String("Paragraph 5 with some text content here.")
    - at /6/0: prop "content": expected "Paragraph 7 with some text content here.", got String("Paragraph 6 with some text content here.")
    - at /7/0: prop "content": expected "Paragraph 8 with some text content here.", got String("Paragraph 7 with some text content here.")
    - at /8/0: prop "content": expected "Paragraph 9 with some text content here.", got String("Paragraph 8 with some text content here.")
    - at /9/0: prop "content": expected "Paragraph 10 with some text content here.", got String("Paragraph 9 with some text content here.")
    - at /10/0: prop "content": expected "Paragraph 11 with some text content here.", got String("Paragraph 10 with some text content here.")
    - at /11/0: prop "content": expected "Paragraph 12 with some text content here.", got String("Paragraph 11 with some text content here.")
    - at /12/0: prop "content": expected "Paragraph 13 with some text content here.", got String("Paragraph 12 with some text content here.")
    - at /13/0: prop "content": expected "Paragraph 14 with some text content here.", got String("Paragraph 13 with some text content here.")
    - at /14/0: prop "content": expected "Paragraph 15 with some text content here.", got String("Paragraph 14 with some text content here.")
    - at /15/0: prop "content": expected "Paragraph 16 with some text content here.", got String("Paragraph 15 with some text content here.")
    - at /16/0: prop "content": expected "Paragraph 17 with some text content here.", got String("Paragraph 16 with some text content here.")
    - at /17/0: prop "content": expected "Paragraph 18 with some text content here.", got String("Paragraph 17 with some text content here.")
    - at /18/0: prop "content": expected "Paragraph 19 with some text content here.", got String("Paragraph 18 with some text content here.")
    - at /19/0: prop "content": expected "Paragraph 20 with some text content here.", got String("Paragraph 19 with some text content here.")
    - at /20/0: prop "content": expected "Paragraph 21 with some text content here.", got String("Paragraph 20 with some text content here.")
    - at /21/0: prop "content": expected "Paragraph 22 with some text content here.", got String("Paragraph 21 with some text content here.")
    - at /22/0: prop "content": expected "Paragraph 23 with some text content here.", got String("Paragraph 22 with some text content here.")
    - at /23/0: prop "content": expected "Paragraph 24 with some text content here.", got String("Paragraph 23 with some text content here.")
    - at /24/0: prop "content": expected "Paragraph 25 with some text content here.", got String("Paragraph 24 with some text content here.")
    - at /25/0: prop "content": expected "Paragraph 26 with some text content here.", got String("Paragraph 25 with some text content here.")
    - at /26/0: prop "content": expected "Paragraph 27 with some text content here.", got String("Paragraph 26 with some text content here.")
    - at /27/0: prop "content": expected "Paragraph 28 with some text content here.", got String("Paragraph 27 with some text content here.")
    - at /28/0: prop "content": expected "Paragraph 29 with some text content here.", got String("Paragraph 28 with some text content here.")
    - at /29/0: prop "content": expected "Paragraph 30 with some text content here.", got String("Paragraph 29 with some text content here.")
    - at /30/0: prop "content": expected "Paragraph 31 with some text content here.", got String("Paragraph 30 with some text content here.")
    - at /31/0: prop "content": expected "Paragraph 32 with some text content here.", got String("Paragraph 31 with some text content here.")
    - at /32/0: prop "content": expected "Paragraph 33 with some text content here.", got String("Paragraph 32 with some text content here.")
    - at /33/0: prop "content": expected "Paragraph 34 with some text content here.", got String("Paragraph 33 with some text content here.")
    - at /34/0: prop "content": expected "Paragraph 35 with some text content here.", got String("Paragraph 34 with some text content here.")
    - at /35/0: prop "content": expected "Paragraph 36 with some text content here.", got String("Paragraph 35 with some text content here.")
    - at /36/0: prop "content": expected "Paragraph 37 with some text content here.", got String("Paragraph 36 with some text content here.")
    - at /37/0: prop "content": expected "Paragraph 38 with some text content here.", got String("Paragraph 37 with some text content here.")
    - at /38/0: prop "content": expected "Paragraph 39 with some text content here.", got String("Paragraph 38 with some text content here.")
    - at /39/0: prop "content": expected "Paragraph 40 with some text content here.", got String("Paragraph 39 with some text content here.")
    - at /40/0: prop "content": expected "Paragraph 41 with some text content here.", got String("Paragraph 40 with some text content here.")
    - at /41/0: prop "content": expected "Paragraph 42 with some text content here.", got String("Paragraph 41 with some text content here.")
    - at /42/0: prop "content": expected "Paragraph 43 with some text content here.", got String("Paragraph 42 with some text content here.")
    - at /43/0: prop "content": expected "Paragraph 44 with some text content here.", got String("Paragraph 43 with some text content here.")
    - at /44/0: prop "content": expected "Paragraph 45 with some text content here.", got String("Paragraph 44 with some text content here.")
    - at /45/0: prop "content": expected "Paragraph 46 with some text content here.", got String("Paragraph 45 with some text content here.")
    - at /46/0: prop "content": expected "Paragraph 47 with some text content here.", got String("Paragraph 46 with some text content here.")
    - at /47/0: prop "content": expected "Paragraph 48 with some text content here.", got String("Paragraph 47 with some text content here.")
    - at /48/0: prop "content": expected "Paragraph 49 with some text content here.", got String("Paragraph 48 with some text content here.")
    - at /49/0: prop "content": expected "Paragraph 50 with some text content here.", got String("Paragraph 49 with some text content here.")
  FAIL: EPUB section and div elements produce their contained block content (fixtures/epub/section-div)
    - at /0: kind: expected "div", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/0/0: node not found (path out of bounds)
    - at /1/0/0: prop "content": expected "Inside a div.", got String("Inside a section.")
  FAIL: EPUB span elements with style/class attributes produce span nodes (fixtures/epub/span-style)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
    - at /0/3: node not found (path out of bounds)
    - at /0/3/0: node not found (path out of bounds)
    - at /0/4: node not found (path out of bounds)
  FAIL: EPUB HTML entities and Unicode decoded correctly in text content (fixtures/epub/special-chars)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
  FAIL: EPUB s element mapped to strikeout node (fixtures/epub/strikeout)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB strong element mapped to strong node (fixtures/epub/strong)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB sub element mapped to subscript node (fixtures/epub/subscript)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB sup element mapped to superscript node (fixtures/epub/superscript)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
  FAIL: EPUB table mapped to table/table_row/table_cell nodes (fixtures/epub/table)
    - at /0: kind: expected "table", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/0/0: node not found (path out of bounds)
    - at /0/0/0/0: node not found (path out of bounds)
    - at /0/0/0/0/0: node not found (path out of bounds)
    - at /0/0/0/1: node not found (path out of bounds)
    - at /0/0/0/1/0: node not found (path out of bounds)
    - at /0/0/1: node not found (path out of bounds)
    - at /0/0/1/0: node not found (path out of bounds)
    - at /0/0/1/0/0: node not found (path out of bounds)
    - at /0/0/1/1: node not found (path out of bounds)
    - at /0/0/1/1/0: node not found (path out of bounds)
  FAIL: EPUB table with thead/th mapped to table_header cells (fixtures/epub/table-header)
    - at /0: kind: expected "table", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/0/0: node not found (path out of bounds)
    - at /0/0/0/0: node not found (path out of bounds)
    - at /0/0/0/0/0: node not found (path out of bounds)
    - at /0/0/0/1: node not found (path out of bounds)
    - at /0/0/0/1/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/1/0/0: node not found (path out of bounds)
    - at /0/1/0/0/0: node not found (path out of bounds)
    - at /0/1/0/1: node not found (path out of bounds)
    - at /0/1/0/1/0: node not found (path out of bounds)
  FAIL: Two-chapter EPUB: each chapter generates a heading and paragraph (fixtures/epub/two-chapters)
    - at /1: kind: expected "paragraph", got "raw_inline"
    - at /1/0: node not found (path out of bounds)
    - at /2: kind: expected "heading", got "paragraph"
    - at /2: prop "level": expected 1, but prop is absent
    - at /2/0: prop "content": expected "ch2", got String("Welcome to the book.")
    - at /3: kind: expected "paragraph", got "heading"
    - at /3/0: prop "content": expected "Thanks for reading.", got String("ch2")
  FAIL: EPUB underline via CSS style mapped to underline node (fixtures/epub/underline)
    - at /0: kind: expected "paragraph", got "raw_inline"
    - at /0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
  FAIL: EPUB unordered list mapped to list node with list_item children (fixtures/epub/unordered-list)
    - at /0: kind: expected "list", got "raw_inline"
    - at /0: prop "ordered": expected false, but prop is absent
    - at /0/0: node not found (path out of bounds)
    - at /0/0/0: node not found (path out of bounds)
    - at /0/1: node not found (path out of bounds)
    - at /0/1/0: node not found (path out of bounds)
    - at /0/2: node not found (path out of bounds)
    - at /0/2/0: node not found (path out of bounds)
1 fixture(s) failed for format "rtf":
  FAIL: Control symbols for characters (fixtures/rtf/special-symbols)
    - at /0/0: prop "content": expected "a b‑c­d\\\\{}", got String("a\u{a0}b‑c\u{ad}d\\{}")
