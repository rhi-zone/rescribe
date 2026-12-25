//! Typed views of the metadata, in both directions.

use crate::ast::{Element, FictionBook, Node, Tag};

/// A person: `<author>`, `<translator>`, or `<publisher>` in `<document-info>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Author {
    pub first_name: Option<String>,
    pub middle_name: Option<String>,
    pub last_name: Option<String>,
    pub nickname: Option<String>,
    pub home_page: Vec<String>,
    pub email: Vec<String>,
    pub id: Option<String>,
}

impl Author {
    pub fn from_element(element: &Element) -> Self {
        Author {
            first_name: element.child_text(&Tag::FirstName),
            middle_name: element.child_text(&Tag::MiddleName),
            last_name: element.child_text(&Tag::LastName),
            nickname: element.child_text(&Tag::Nickname),
            home_page: all_text(element, &Tag::HomePage),
            email: all_text(element, &Tag::Email),
            id: element.child_text(&Tag::Id),
        }
    }

    /// `tag` says what the person did: [`Tag::Author`], [`Tag::Translator`] or [`Tag::Publisher`].
    pub fn to_element(&self, tag: Tag) -> Element {
        Element::new(tag).with_children(
            [
                (Tag::FirstName, self.first_name.as_slice()),
                (Tag::MiddleName, self.middle_name.as_slice()),
                (Tag::LastName, self.last_name.as_slice()),
                (Tag::Nickname, self.nickname.as_slice()),
                (Tag::HomePage, &self.home_page),
                (Tag::Email, &self.email),
                (Tag::Id, self.id.as_slice()),
            ]
            .into_iter()
            .flat_map(|(tag, values)| {
                values
                    .iter()
                    .map(move |v| Element::new(tag.clone()).with_text(v.as_str()).into())
            }),
        )
    }

    /// First, middle and last name, or the nickname if there are none.
    pub fn display_name(&self) -> String {
        let names: Vec<&str> = [&self.first_name, &self.middle_name, &self.last_name]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .filter(|name| !name.is_empty())
            .collect();
        if names.is_empty() {
            self.nickname.clone().unwrap_or_default()
        } else {
            names.join(" ")
        }
    }
}

/// A series the book belongs to: `<sequence>`.
///
/// Series can lie inside series. A list of them has each one directly before those inside it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Series {
    pub name: String,
    /// The book's place in the series. The schema wants an integer.
    pub number: Option<String>,
    /// How many series this one is inside.
    pub depth: usize,
}

impl Series {
    /// The series that `element` stands for, without those inside it.
    pub fn from_element(element: &Element) -> Self {
        Series {
            name: element.attr("name").unwrap_or_default().to_string(),
            number: element.attr("number").map(str::to_string),
            depth: 0,
        }
    }

    /// All series in `parent`, such as `<title-info>`.
    pub fn all_in(parent: &Element) -> Vec<Self> {
        let mut series = Vec::new();
        let mut open = vec![parent.children_with(&Tag::Sequence)];
        while let Some(elements) = open.last_mut() {
            match elements.next() {
                Some(element) => {
                    series.push(Series {
                        depth: open.len() - 1,
                        ..Series::from_element(element)
                    });
                    open.push(element.children_with(&Tag::Sequence));
                }
                None => {
                    open.pop();
                }
            }
        }
        series
    }

    /// The outermost of `series` as elements, with the others inside them. One that is deeper than
    /// the list accounts for goes into the one before it.
    pub fn to_elements(series: &[Series]) -> Vec<Element> {
        let mut parent = Element::new(Tag::PublishInfo);
        let mut open: Vec<Element> = Vec::new();
        for s in series {
            close(&mut open, s.depth, &mut parent);
            let mut element = Element::new(Tag::Sequence).with_attribute("name", s.name.as_str());
            if let Some(number) = &s.number {
                element = element.with_attribute("number", number.as_str());
            }
            open.push(element);
        }
        close(&mut open, 0, &mut parent);
        std::mem::take(&mut parent.children)
            .into_iter()
            .filter_map(|n| match n {
                Node::Element(e) => Some(e),
                _ => None,
            })
            .collect()
    }
}

/// Put the innermost of the open elements into their parents until `depth` are left.
fn close(open: &mut Vec<Element>, depth: usize, outermost: &mut Element) {
    while open.len() > depth {
        let Some(element) = open.pop() else {
            return;
        };
        let parent = open.last_mut().unwrap_or(outermost);
        parent.children.push(element.into());
    }
}

/// `<date>`: free text, and the date it means.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Date {
    pub text: String,
    /// The schema wants `YYYY-MM-DD`.
    pub value: Option<String>,
}

impl Date {
    pub fn from_element(element: &Element) -> Self {
        Date {
            text: element.text().trim().to_string(),
            value: element.attr("value").map(str::to_string),
        }
    }

    pub fn to_element(&self) -> Element {
        let mut element = Element::new(Tag::Date);
        if let Some(value) = &self.value {
            element = element.with_attribute("value", value.as_str());
        }
        element.with_text(self.text.as_str())
    }
}

/// The printed edition: `<publish-info>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PublishInfo {
    pub book_name: Option<String>,
    pub publisher: Option<String>,
    pub city: Option<String>,
    pub year: Option<String>,
    pub isbn: Option<String>,
    pub series: Vec<Series>,
}

impl PublishInfo {
    pub fn from_element(element: &Element) -> Self {
        PublishInfo {
            book_name: element.child_text(&Tag::BookName),
            publisher: element.child_text(&Tag::Publisher),
            city: element.child_text(&Tag::City),
            year: element.child_text(&Tag::Year),
            isbn: element.child_text(&Tag::Isbn),
            series: Series::all_in(element),
        }
    }

    pub fn to_element(&self) -> Element {
        let texts = [
            (Tag::BookName, &self.book_name),
            (Tag::Publisher, &self.publisher),
            (Tag::City, &self.city),
            (Tag::Year, &self.year),
            (Tag::Isbn, &self.isbn),
        ];
        Element::new(Tag::PublishInfo)
            .with_children(texts.into_iter().filter_map(|(tag, text)| {
                Some(Element::new(tag).with_text(text.as_deref()?).into())
            }))
            .with_children(
                Series::to_elements(&self.series)
                    .into_iter()
                    .map(Node::from),
            )
    }
}

/// What `<title-info>` says about the book.
impl FictionBook {
    pub fn authors(&self) -> Vec<Author> {
        self.people(&Tag::Author)
    }

    pub fn translators(&self) -> Vec<Author> {
        self.people(&Tag::Translator)
    }

    pub fn genres(&self) -> Vec<String> {
        self.title_info()
            .map(|info| all_text(info, &Tag::Genre))
            .unwrap_or_default()
    }

    pub fn series(&self) -> Vec<Series> {
        self.title_info().map(Series::all_in).unwrap_or_default()
    }

    pub fn date(&self) -> Option<Date> {
        self.title_info()?.child(&Tag::Date).map(Date::from_element)
    }

    pub fn lang(&self) -> Option<String> {
        self.title_info()?.child_text(&Tag::Lang)
    }

    pub fn src_lang(&self) -> Option<String> {
        self.title_info()?.child_text(&Tag::SrcLang)
    }

    pub fn annotation(&self) -> Option<&Element> {
        self.title_info()?.child(&Tag::Annotation)
    }

    /// Ids of the binaries that show the cover.
    pub fn cover_images(&self) -> Vec<&str> {
        self.title_info()
            .and_then(|info| info.child(&Tag::Coverpage))
            .into_iter()
            .flat_map(|cover| cover.elements().filter(|e| e.tag == Tag::Image))
            .filter_map(|image| image.attr("href")?.strip_prefix('#'))
            .collect()
    }

    pub fn publish_info(&self) -> Option<PublishInfo> {
        self.description()?
            .child(&Tag::PublishInfo)
            .map(PublishInfo::from_element)
    }

    fn people(&self, tag: &Tag) -> Vec<Author> {
        self.title_info()
            .into_iter()
            .flat_map(|info| info.children_with(tag))
            .map(Author::from_element)
            .collect()
    }
}

fn all_text(element: &Element, tag: &Tag) -> Vec<String> {
    element
        .children_with(tag)
        .map(|e| e.text().trim().to_string())
        .collect()
}
