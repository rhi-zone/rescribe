//! Mappings between the names of RIS and those of other bibliography formats.

/// Map RIS reference types to BibTeX types.
pub fn ris_type_to_bibtex(ris_type: &str) -> &'static str {
    match ris_type {
        "JOUR" => "article",
        "BOOK" => "book",
        "CHAP" | "SECT" => "incollection",
        "CONF" | "CPAPER" => "inproceedings",
        "THES" => "phdthesis",
        "RPRT" => "techreport",
        "MGZN" | "NEWS" => "article",
        "ELEC" | "WEB" => "online",
        "COMP" => "software",
        "DATA" => "dataset",
        "ABST" | "INPR" | "JFULL" => "article",
        "EDBOOK" => "book",
        "MANSCPT" | "UNPB" => "unpublished",
        "PAMP" => "booklet",
        "SER" => "book",
        _ => "misc",
    }
}

/// Map BibTeX reference types to RIS types.
pub fn bibtex_type_to_ris(bibtex: &str) -> &'static str {
    match bibtex.to_lowercase().as_str() {
        "article" => "JOUR",
        "book" => "BOOK",
        "incollection" | "inbook" | "suppbook" => "CHAP",
        "inproceedings" | "conference" => "CONF",
        "phdthesis" | "mastersthesis" | "thesis" => "THES",
        "techreport" | "report" => "RPRT",
        "patent" => "PAT",
        "collection" => "EDBOOK",
        "online" | "electronic" | "www" => "ELEC",
        "software" => "COMP",
        "dataset" => "DATA",
        "unpublished" => "UNPB",
        "booklet" => "PAMP",
        "proceedings" => "CONF",
        "manual" => "BOOK",
        _ => "GEN",
    }
}

/// Map BibTeX field names to RIS tags.
pub fn bibtex_field_to_ris(field: &str) -> Option<&'static str> {
    match field {
        "author" => Some("AU"),
        "editor" => Some("A2"),
        "title" => Some("TI"),
        "journal" | "journaltitle" => Some("JO"),
        "booktitle" | "maintitle" => Some("T2"),
        "year" | "date" => Some("PY"),
        "volume" => Some("VL"),
        "number" | "issue" => Some("IS"),
        "publisher" | "school" | "institution" => Some("PB"),
        "address" | "location" => Some("CY"),
        "doi" => Some("DO"),
        "url" => Some("UR"),
        "abstract" => Some("AB"),
        "keywords" | "keyword" => Some("KW"),
        "isbn" | "issn" => Some("SN"),
        "edition" => Some("ET"),
        "note" | "annote" | "annotation" => Some("N1"),
        "series" => Some("T3"),
        "shorttitle" => Some("ST"),
        "language" | "langid" => Some("LA"),
        "urldate" => Some("Y2"),
        "type" => Some("M3"),
        _ => None,
    }
}

/// Map CSL JSON types to RIS types.
pub fn csl_type_to_ris(csl: &str) -> &'static str {
    match csl {
        "article" | "article-journal" => "JOUR",
        "article-magazine" => "MGZN",
        "article-newspaper" => "NEWS",
        "book" => "BOOK",
        "chapter" => "CHAP",
        "paper-conference" => "CONF",
        "thesis" => "THES",
        "report" => "RPRT",
        "webpage" | "post-weblog" => "ELEC",
        "software" => "COMP",
        "dataset" => "DATA",
        "bill" => "BILL",
        "legislation" => "STAT",
        "entry-dictionary" => "DICT",
        "entry-encyclopedia" => "ENCYC",
        "figure" => "FIGURE",
        "graphic" => "ART",
        "hearing" => "HEAR",
        "legal_case" => "CASE",
        "manuscript" => "MANSCPT",
        "map" => "MAP",
        "motion_picture" => "MPCT",
        "musical_score" => "MUSIC",
        "pamphlet" => "PAMP",
        "patent" => "PAT",
        "personal_communication" => "PCOMM",
        "song" => "SOUND",
        "standard" => "STAND",
        _ => "GEN",
    }
}

/// Map CSL variable names to RIS tags. The tag for `container-title` depends
/// on the reference type.
pub fn csl_field_to_ris(field: &str) -> Option<&'static str> {
    match field {
        "author" => Some("AU"),
        "editor" => Some("A2"),
        "title" => Some("TI"),
        "title-short" => Some("ST"),
        "collection-title" => Some("T3"),
        "issued" => Some("PY"),
        "accessed" => Some("Y2"),
        "volume" => Some("VL"),
        "issue" => Some("IS"),
        "number-of-volumes" => Some("NV"),
        "publisher" => Some("PB"),
        "publisher-place" => Some("CY"),
        "edition" => Some("ET"),
        "DOI" => Some("DO"),
        "URL" => Some("UR"),
        "ISBN" | "ISSN" => Some("SN"),
        "abstract" => Some("AB"),
        "keyword" => Some("KW"),
        "note" | "annote" => Some("N1"),
        "language" => Some("LA"),
        "genre" => Some("M3"),
        "call-number" => Some("CN"),
        _ => None,
    }
}

/// Map EndNote XML fields to RIS tags. A field is named by the path of its
/// element in the `record`, without `contributors/`. The tag for
/// `titles/secondary-title` depends on the reference type.
pub fn endnote_field_to_ris(path: &str) -> Option<&'static str> {
    match path {
        "authors/author" => Some("AU"),
        "secondary-authors/author" => Some("A2"),
        "tertiary-authors/author" => Some("A3"),
        "subsidiary-authors/author" => Some("A4"),
        "auth-address" => Some("AD"),
        "titles/title" => Some("TI"),
        "titles/tertiary-title" => Some("T3"),
        "titles/short-title" => Some("ST"),
        "volume" => Some("VL"),
        "number" => Some("IS"),
        "num-vols" => Some("NV"),
        "section" => Some("SE"),
        "edition" => Some("ET"),
        "publisher" => Some("PB"),
        "pub-location" => Some("CY"),
        "dates/year" => Some("PY"),
        "access-date" => Some("Y2"),
        "isbn" | "issn" => Some("SN"),
        "electronic-resource-num" => Some("DO"),
        "keywords/keyword" => Some("KW"),
        "abstract" => Some("AB"),
        "notes" => Some("N1"),
        "language" => Some("LA"),
        "work-type" => Some("M3"),
        "accession-num" => Some("AN"),
        "call-num" => Some("CN"),
        "remote-database-name" => Some("DB"),
        "remote-database-provider" => Some("DP"),
        "custom1" => Some("C1"),
        "custom2" => Some("C2"),
        "custom3" => Some("C3"),
        "custom4" => Some("C4"),
        "custom5" => Some("C5"),
        "custom6" => Some("C6"),
        "custom7" => Some("C7"),
        _ => None,
    }
}

/// Map EndNote reference types, given by name or by number, to RIS types.
pub fn endnote_type_to_ris(name_or_number: &str) -> &'static str {
    match name_or_number {
        "Aggregated Database" | "55" => "AGGR",
        "Ancient Text" | "51" => "ANCIENT",
        "Artwork" | "2" => "ART",
        "Audiovisual Material" | "3" => "ADVS",
        "Bill" | "4" => "BILL",
        "Blog" | "56" => "BLOG",
        "Book" | "6" => "BOOK",
        "Book Section" | "5" => "CHAP",
        "Case" | "7" => "CASE",
        "Catalog" | "8" => "CTLG",
        "Chart or Table" | "38" => "CHART",
        "Classical Work" | "49" => "CLSWK",
        "Computer Program" | "9" => "COMP",
        "Conference Paper" | "47" => "CPAPER",
        "Conference Proceedings" | "10" => "CONF",
        "Dataset" | "59" => "DATA",
        "Dictionary" | "52" => "DICT",
        "Edited Book" | "28" => "EDBOOK",
        "Electronic Article" | "43" => "EJOUR",
        "Electronic Book" | "44" => "EBOOK",
        "Electronic Book Section" | "60" => "ECHAP",
        "Encyclopedia" | "53" => "ENCYC",
        "Equation" | "39" => "EQUA",
        "Figure" | "37" => "FIGURE",
        "Film or Broadcast" | "21" => "MPCT",
        "Government Document" | "46" => "GOVDOC",
        "Grant" | "54" => "GRNT",
        "Hearing" | "14" => "HEAR",
        "Journal Article" | "17" => "JOUR",
        "Legal Rule or Regulation" | "50" => "LEGAL",
        "Magazine Article" | "19" => "MGZN",
        "Manuscript" | "36" => "MANSCPT",
        "Map" | "20" => "MAP",
        "Music" | "61" => "MUSIC",
        "Newspaper Article" | "23" => "NEWS",
        "Online Database" | "45" => "DBASE",
        "Online Multimedia" | "48" => "MULTI",
        "Pamphlet" | "24" => "PAMP",
        "Patent" | "25" => "PAT",
        "Personal Communication" | "26" => "PCOMM",
        "Report" | "27" => "RPRT",
        "Serial" | "57" => "SER",
        "Standard" | "58" => "STAND",
        "Statute" | "31" => "STAT",
        "Thesis" | "32" => "THES",
        "Unpublished Work" | "34" => "UNPB",
        "Web Page" | "12" => "ELEC",
        _ => "GEN",
    }
}

/// Map common values of the JATS `publication-type` attribute, which has no
/// fixed vocabulary, to RIS types.
pub fn jats_publication_type_to_ris(publication_type: &str) -> &'static str {
    match publication_type {
        "journal" => "JOUR",
        "book" => "BOOK",
        "chapter" => "CHAP",
        "confproc" | "conference" => "CONF",
        "thesis" => "THES",
        "report" => "RPRT",
        "web" | "webpage" | "website" => "ELEC",
        "software" => "COMP",
        "data" => "DATA",
        "patent" => "PAT",
        "newspaper" => "NEWS",
        _ => "GEN",
    }
}
