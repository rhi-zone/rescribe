//! Reference types, and what the elements of a record mean for each.

use crate::Record;

/// The item types of Zotero that EndNote's reference types correspond to, as
/// far as the meaning of an element depends on them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Item {
    Bill,
    Blog,
    Book,
    BookSection,
    Case,
    Conference,
    Dictionary,
    Document,
    Encyclopedia,
    Film,
    Hearing,
    Journal,
    Magazine,
    Manuscript,
    Map,
    Newspaper,
    Patent,
    Report,
    Software,
    Statute,
    Thesis,
    WebPage,
    Other,
}

pub(super) type RefType = (&'static str, &'static str, Item);

/// Numbers and names of EndNote's reference types.
const REF_TYPES: [RefType; 48] = [
    ("2", "Artwork", Item::Other),
    ("3", "Audiovisual Material", Item::Other),
    ("4", "Bill", Item::Bill),
    ("5", "Book Section", Item::BookSection),
    ("6", "Book", Item::Book),
    ("7", "Case", Item::Case),
    ("8", "Catalog", Item::Book),
    ("9", "Computer Program", Item::Software),
    ("10", "Conference Proceedings", Item::Conference),
    ("12", "Web Page", Item::WebPage),
    ("13", "Generic", Item::Document),
    ("14", "Hearing", Item::Hearing),
    ("17", "Journal Article", Item::Journal),
    ("19", "Magazine Article", Item::Magazine),
    ("20", "Map", Item::Map),
    ("21", "Film or Broadcast", Item::Film),
    ("23", "Newspaper Article", Item::Newspaper),
    ("24", "Pamphlet", Item::Manuscript),
    ("25", "Patent", Item::Patent),
    ("26", "Personal Communication", Item::Other),
    ("27", "Report", Item::Report),
    ("28", "Edited Book", Item::Book),
    ("31", "Statute", Item::Statute),
    ("32", "Thesis", Item::Thesis),
    ("34", "Unpublished Work", Item::Manuscript),
    ("36", "Manuscript", Item::Manuscript),
    ("37", "Figure", Item::Other),
    ("38", "Chart or Table", Item::Other),
    ("39", "Equation", Item::Other),
    ("43", "Electronic Article", Item::Journal),
    ("44", "Electronic Book", Item::Book),
    ("45", "Online Database", Item::WebPage),
    ("46", "Government Document", Item::Bill),
    ("47", "Conference Paper", Item::Other),
    ("48", "Online Multimedia", Item::WebPage),
    ("49", "Classical Work", Item::Book),
    ("50", "Legal Rule or Regulation", Item::Report),
    ("51", "Ancient Text", Item::Book),
    ("52", "Dictionary", Item::Dictionary),
    ("53", "Encyclopedia", Item::Encyclopedia),
    ("54", "Grant", Item::Report),
    ("55", "Aggregated Database", Item::WebPage),
    ("56", "Blog", Item::Blog),
    ("57", "Serial", Item::Book),
    ("58", "Standard", Item::Report),
    ("59", "Dataset", Item::Report),
    ("60", "Electronic Book Section", Item::BookSection),
    ("61", "Music", Item::Other),
];

impl Item {
    pub(super) fn of(record: Record<'_>) -> Item {
        let number = record.ref_type();
        Item::from_ref_type(record.ref_type_name(), number.as_deref().unwrap_or(""))
    }

    /// The name takes precedence over the number.
    pub(super) fn from_ref_type(name: Option<&str>, number: &str) -> Item {
        let find = |matches: &dyn Fn(&RefType) -> bool| REF_TYPES.iter().find(|t| matches(t));
        name.and_then(|name| find(&|t| t.1 == name.trim()))
            .or_else(|| find(&|t| t.0 == number.trim()))
            .map_or(Item::Journal, |t| t.2)
    }

    pub(super) fn is_periodical(self) -> bool {
        matches!(self, Item::Journal | Item::Magazine | Item::Newspaper)
    }

    /// What `<isbn>` holds.
    pub(super) fn isbn_scheme(self) -> &'static str {
        match self {
            Item::Report => "report-number",
            Item::Patent => "patent-number",
            item if item.is_periodical() => "issn",
            _ => "isbn",
        }
    }

    /// The `field:role` of an element.
    pub(super) fn role(self, path: &str) -> &'static str {
        use Item::*;
        match path {
            "authors/author" => "author",
            "secondary-authors/author" => match self {
                Journal | BookSection | Conference | Dictionary | Document | Encyclopedia => {
                    "editor"
                }
                _ => "misc",
            },
            "tertiary-authors/author" if self == Book => "editor",
            "titles/title" => "title",
            "titles/secondary-title" => match self {
                Journal | Magazine | Newspaper | BookSection | Blog | Dictionary | Encyclopedia
                | WebPage | Bill | Statute | Case => "container_title",
                _ => "misc",
            },
            "custom3" if self == Conference => "container_title",
            "custom1" if self == Conference => "publisher_location",
            "pub-location" if self != Conference => "publisher_location",
            "publisher" if !matches!(self, Case | Patent) => "publisher",
            "edition" if !matches!(self, Bill | Hearing | Statute | Software) => "edition",
            "volume" if !matches!(self, Patent | WebPage | Statute) => "volume",
            "number" if matches!(self, Journal | Magazine) => "issue",
            "issue" if self != BookSection => "issue",
            "pages" if !matches!(self, Book | Thesis | Manuscript | Film) => "page_first",
            _ => "misc",
        }
    }

    /// The element for a role, and whether it also has that role when read.
    pub(super) fn path(self, role: &str) -> Option<(&'static str, bool)> {
        const PATHS: [&str; 14] = [
            "authors/author",
            "secondary-authors/author",
            "tertiary-authors/author",
            "titles/title",
            "titles/secondary-title",
            "custom3",
            "custom1",
            "pub-location",
            "publisher",
            "edition",
            "volume",
            "number",
            "issue",
            "pages",
        ];
        let role = if role == "page_last" {
            "page_first"
        } else {
            role
        };
        if let Some(path) = PATHS.into_iter().find(|path| self.role(path) == role) {
            return (role != "misc").then_some((path, true));
        }
        match role {
            "editor" => Some(("secondary-authors/author", false)),
            "container_title" => Some(("titles/secondary-title", false)),
            "page_first" => Some(("pages", false)),
            _ => None,
        }
    }

    /// The element for the series that something is part of.
    pub(super) fn series_path(self) -> &'static str {
        match self {
            Item::Book | Item::Report | Item::Software | Item::Map => "titles/secondary-title",
            _ => "titles/tertiary-title",
        }
    }
}

/// EndNote's reference type for one from another format: BibTeX or biblatex,
/// CSL, RIS, or JATS's `publication-type`.
pub(super) fn ref_type_for(foreign: &str) -> Option<RefType> {
    let number = match foreign {
        "article" | "article-journal" | "journal" | "review" | "review-book" | "JOUR" | "ABST"
        | "INPR" | "JFULL" => "17",
        "article-magazine" | "MGZN" => "19",
        "article-newspaper" | "newspaper" | "NEWS" => "23",
        "book" | "mvbook" | "manual" | "BOOK" => "6",
        "collection" | "mvcollection" | "EDBOOK" => "28",
        "inbook" | "incollection" | "bookinbook" | "suppbook" | "suppcollection" | "chapter"
        | "CHAP" => "5",
        "EBOOK" => "44",
        "ECHAP" => "60",
        "EJOUR" => "43",
        "proceedings" | "mvproceedings" | "conference" | "inproceedings" | "paper-conference"
        | "confproc" | "CONF" => "10",
        "speech" | "CPAPER" | "SLIDE" => "47",
        "thesis" | "phdthesis" | "mastersthesis" | "THES" => "32",
        "report" | "techreport" | "RPRT" => "27",
        "online" | "electronic" | "www" | "webpage" | "web" | "website" | "post" | "ELEC"
        | "ICOMM" => "12",
        "post-weblog" | "BLOG" => "56",
        "software" | "COMP" => "9",
        "dataset" | "data" | "DATA" => "59",
        "patent" | "PAT" => "25",
        "map" | "MAP" => "20",
        "unpublished" | "UNPB" | "UNPD" => "34",
        "manuscript" | "MANSCPT" => "36",
        "booklet" | "pamphlet" | "PAMP" => "24",
        "personal_communication" | "letter" | "interview" | "PCOMM" => "26",
        "periodical" | "SER" => "57",
        "standard" | "STAND" => "58",
        "legal_case" | "jurisdiction" | "CASE" => "7",
        "legislation" | "STAT" => "31",
        "regulation" | "LEGAL" => "50",
        "bill" | "BILL" | "UNBILL" => "4",
        "hearing" | "HEAR" => "14",
        "entry-dictionary" | "DICT" => "52",
        "entry" | "entry-encyclopedia" | "inreference" | "ENCYC" => "53",
        "motion_picture" | "broadcast" | "movie" | "MPCT" => "21",
        "video" | "VIDEO" | "ADVS" => "3",
        "song" | "musical_score" | "music" | "audio" | "MUSIC" | "SOUND" => "61",
        "graphic" | "artwork" | "image" | "ART" => "2",
        "figure" | "FIGURE" => "37",
        "CHART" => "38",
        "EQUA" => "39",
        "classic" | "CLSWK" => "49",
        "ANCIENT" => "51",
        "AGGR" => "55",
        "CTLG" => "8",
        "DBASE" => "45",
        "GOVDOC" => "46",
        "GRNT" => "54",
        "MULTI" => "48",
        "misc" | "document" | "other" | "GEN" => "13",
        _ => return None,
    };
    REF_TYPES.into_iter().find(|t| t.0 == number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_depend_on_the_type() {
        let item = |name| Item::from_ref_type(Some(name), "");
        assert_eq!(item("Book").role("secondary-authors/author"), "misc");
        assert_eq!(item("Book").role("tertiary-authors/author"), "editor");
        assert_eq!(
            item("Book Section").role("secondary-authors/author"),
            "editor"
        );
        assert_eq!(item("Report").role("titles/secondary-title"), "misc");
        assert_eq!(
            item("Conference Proceedings").path("container_title"),
            Some(("custom3", true))
        );
        assert_eq!(
            item("Newspaper Article").path("issue"),
            Some(("issue", true))
        );
        assert_eq!(item("Case").path("publisher"), None);
        assert_eq!(
            Item::from_ref_type(None, " 25 ").isbn_scheme(),
            "patent-number"
        );
        assert_eq!(Item::from_ref_type(None, ""), Item::Journal);
    }

    #[test]
    fn a_role_is_read_from_where_it_is_written() {
        for (_, name, item) in REF_TYPES {
            for role in [
                "author",
                "editor",
                "title",
                "container_title",
                "publisher",
                "issue",
            ] {
                if let Some((path, true)) = item.path(role) {
                    assert_eq!(item.role(path), role, "{name}");
                }
            }
        }
    }
}
