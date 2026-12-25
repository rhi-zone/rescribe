//! What the control words of RTF 1.9.1 act on.
//!
//! Words that occur only inside of groups kept verbatim (the style sheet, list
//! tables, drawing objects, math, …) are not listed.

/// The kind of thing a control word applies to, for words that have no
/// handling of their own in the parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Character property.
    Char,
    /// Starts the properties for one kind of script. Of the words that can be
    /// chosen from, the last one says what kind the text is.
    CharRun,
    /// Border around the characters.
    CharBorder,
    /// Belongs to the last [`Scope::CharRun`] word.
    CharRunPart,
    /// Paragraph property.
    Para,
    /// Starts an array of numbers.
    ParaArray,
    /// Element of the array last started.
    ParaArrayPart,
    /// Starts the description of a paragraph border.
    ParaBorder,
    /// Describes the border last started, on a paragraph, run, row or cell.
    BorderPart,
    /// Kind or leader of the tab stop that follows.
    TabKind,
    /// A tab stop position.
    Tab,
    /// Row or cell definition.
    Row,
    /// Starts the description of a row or cell border.
    RowBorder,
    /// Stands for generated text, at its place in the paragraph.
    Generated,
    /// A break or mark at its place in the paragraph.
    Mark,
    /// Document or section property.
    Document,
    /// Starts the description of a page border.
    PageBorder,
    Unknown,
}

/// Characters that have a control word.
pub(crate) fn special_char(name: &str) -> Option<char> {
    Some(match name {
        "tab" => '\t',
        "emdash" => '\u{2014}',
        "endash" => '\u{2013}',
        "emspace" => '\u{2003}',
        "enspace" => '\u{2002}',
        "qmspace" => '\u{2005}',
        "bullet" => '\u{2022}',
        "lquote" => '\u{2018}',
        "rquote" => '\u{2019}',
        "ldblquote" => '\u{201C}',
        "rdblquote" => '\u{201D}',
        "zwbo" => '\u{200B}',
        "zwnbo" => '\u{2060}',
        "zwj" => '\u{200D}',
        "zwnj" => '\u{200C}',
        "ltrmark" => '\u{200E}',
        "rtlmark" => '\u{200F}',
        _ => return None,
    })
}

#[rustfmt::skip]
pub(crate) fn scope(name: &str) -> Scope {
    match name {
        "tqr" | "tqc" | "tqdec" | "tldot" | "tlmdot" | "tlhyph" | "tlul" | "tlth" | "tleq"
        | "jclisttab" => Scope::TabKind,
        "tx" | "tb" => Scope::Tab,

        "brdrt" | "brdrb" | "brdrl" | "brdrr" | "brdrbtw" | "brdrbar" | "box" => Scope::ParaBorder,
        "brsp" => Scope::BorderPart,
        _ if name.starts_with("brdr") => Scope::BorderPart,

        "rtlch" | "ltrch" | "loch" | "hich" | "dbch" | "fcs" => Scope::CharRun,
        "chbrdr" => Scope::CharBorder,
        "af" | "afs" | "ab" | "ai" | "acaps" | "acf" | "adn" | "aexpnd" | "aoutl"
        | "ascaps" | "ashad" | "astrike" | "aul" | "auld" | "auldb" | "aulnone" | "aulw" | "aup"
        | "alang" => Scope::CharRunPart,

        "dn" | "up" | "expnd" | "expndtw" | "kerning" | "charscalex" | "chcfpat" | "chcbpat"
        | "chshdng" | "highlight" | "shad" | "outl" | "embo" | "impr" | "animtext" | "cs" | "cgrid"
        | "g" | "gcw" | "gridtbl" | "langfe" | "langnp" | "langfenp" | "noproof" | "ulc"
        | "insrsid" | "charrsid" | "delrsid" | "revised" | "deleted" | "revauth" | "revdttm"
        | "revauthdel" | "revdttmdel" | "crauth" | "crdate" | "mvf" | "mvt" | "mvauth" | "mvdate"
        | "webhidden" | "accnone" | "accdot" | "acccomma" | "acccircle" | "accunderdot"
        | "horzvert" | "twoinone" | "fittext" | "cchs" | "chhres" | "spv" | "nosectexpand"
        | "chbghoriz" | "chbgvert" | "chbgfdiag" | "chbgbdiag" | "chbgcross" | "chbgdcross"
        | "chbgdkhoriz" | "chbgdkvert" | "chbgdkfdiag" | "chbgdkbdiag" | "chbgdkcross"
        | "chbgdkdcross" | "hres" | "disabled" | "protect" | "htmlrtf" => Scope::Char,

        "li" | "fi" | "ri" | "rin" | "lin" | "cufi" | "culi" | "curi" | "sa" | "sb" | "sl"
        | "slmult" | "sbauto" | "saauto" | "lisa" | "lisb" | "keep" | "keepn" | "widctlpar"
        | "nowidctlpar" | "hyphpar" | "ltrpar" | "rtlpar" | "adjustright" | "wrapdefault"
        | "faauto" | "fahang" | "facenter" | "faroman" | "favar" | "fafixed" | "nooverflow"
        | "noline" | "sbys" | "itap" | "s" | "contextualspace" | "pagebb" | "pararsid"
        | "level" | "absw" | "absh" | "absnoovrlp" | "phmrg" | "phpg" | "phcol" | "posx"
        | "posnegx" | "posxc" | "posxi" | "posxo" | "posxl" | "posxr" | "pvmrg" | "pvpg" | "pvpara"
        | "posy" | "posnegy" | "posyil" | "posyt" | "posyc" | "posyb" | "posyin" | "posyout"
        | "dxfrtext" | "dfrmtxtx" | "dfrmtxty" | "overlay" | "wrapthrough" | "wraptight"
        | "wraparound" | "nowrap" | "dropcapli" | "dropcapt" | "abslock" | "indmirror" | "aspalpha"
        | "aspnum" | "nosnaplinegrid" | "nowwrap" | "nocwrap" | "collapsed" | "shading" | "cfpat"
        | "cbpat" | "bghoriz" | "bgvert" | "bgfdiag" | "bgbdiag" | "bgcross" | "bgdcross"
        | "bgdkhoriz" | "bgdkvert" | "bgdkfdiag" | "bgdkbdiag" | "bgdkcross" | "bgdkdcross"
        | "txbxtwalways" | "txbxtwfirstlast" | "txbxtwfirst" | "txbxtwlast" | "txbxtwno"
        | "subdocument" | "stextflow" | "frmtxlrtb" | "frmtxtbrl" | "frmtxbtlr" | "frmtxlrtbv"
        | "frmtxtbrlv" | "pnrnot" | "pnrauth" | "pnrdate" | "yts" | "prauth" | "prdate"
        | "dfrauth" | "dfrdate" => Scope::Para,
        "pnrstart" | "dfrstart" => Scope::ParaArray,
        "pnrxst" | "pnrrgb" | "pnrnfc" | "pnrpnbr" | "pnrstop" | "dfrxst" | "dfrstop"
            => Scope::ParaArrayPart,
        // Which part of the table the paragraph's cell is, for the table style.
        _ if name.starts_with("tsc") && !name.starts_with("tscell") && !name.starts_with("tscband")
            => Scope::Para,
        "tscbandhorzodd" | "tscbandhorzeven" | "tscbandvertodd" | "tscbandverteven" => Scope::Para,

        "chftn" | "chpgn" | "chdate" | "chdpl" | "chdpa" | "chtime" | "chatn" | "chftnsep"
        | "chftnsepc" | "sectnum" => Scope::Generated,
        "page" | "column" | "softpage" | "softcol" | "softline" | "softlheight" | "lbr"
        | "nestcell" | "nestrow" | "objattph" | "ptablnone" | "ptabldot" | "ptablminus" | "ptabluscore"
        | "ptablmdot" | "pmartabql" | "pmartabqc" | "pmartabqr" | "pindtabql" | "pindtabqc"
        | "pindtabqr" => Scope::Mark,

        "pgbrdrt" | "pgbrdrb" | "pgbrdrl" | "pgbrdrr" => Scope::PageBorder,

        "trackmoves" | "trackformatting" | "truncatefontheight" | "truncex" | "transmf" | "tsd"
            => Scope::Document,
        "irow" | "irowband" | "lastrow" | "ltrrow" | "rtlrow" | "tcelld" | "ts" | "taprtl"
        | "tabsnoovrlp" | "tblrsid" => Scope::Row,
        _ if name.starts_with("trbrdr") || name.starts_with("clbrdr") => Scope::RowBorder,
        _ if ["tr", "cl", "tblind", "tbllk", "tpos", "tph", "tpv", "tdfrmtxt", "rawcl", "cellx",
            "tscell", "tsrowd", "tsbrdr", "tsvertal", "tsnowrap", "tsbg", "tscband"]
            .iter()
            .any(|p| name.starts_with(p)) => Scope::Row,

        _ if is_document_word(name) => Scope::Document,
        _ => Scope::Unknown,
    }
}

#[rustfmt::skip]
fn is_document_word(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "pg", "sect", "sbk", "marg", "paper", "gutter", "aftn", "sftn", "saftn", "ftn", "aend",
        "end", "deflang", "adeflang", "stshf", "themelang", "hyph", "view", "line", "dgh", "dgv",
        "col", "cocoa", "header", "footer", "vertal", "stylesort", "lyt", "protlevel", "rsid",
        "private", "bdr", "nob",
    ];
    PREFIXES.iter().any(|p| name.starts_with(p)) || matches!(name,
        "ansi" | "mac" | "pc" | "pca" | "ansicpg" | "fbidis" | "deff" | "adeff" | "deftab"
        | "facingp" | "landscape" | "lndscpsxn" | "titlepg" | "widowctrl" | "makebackup"
        | "defformat" | "psover" | "doctemp" | "windowcaption" | "doctype" | "ilfomacatclnup"
        | "horzdoc" | "vertdoc" | "jcompress" | "jexpand" | "lnongrid" | "dgsnap" | "dgmargin"
        | "fet" | "psz" | "rtldoc" | "ltrdoc" | "rtlgutter" | "ltrsect" | "rtlsect" | "formprot"
        | "allprot" | "formshade" | "formdisp" | "printdata" | "revprot" | "revisions" | "revprop"
        | "revbar" | "annotprot" | "readprot" | "readonlyrecommended" | "enforceprot" | "stylelock"
        | "stylelockenforced" | "stylelockbackcomp" | "autofmtoverride" | "ds" | "binfsxn"
        | "binsxn" | "stextflowsxn" | "pnseclvl" | "cvmme" | "fracwidth" | "fromtext" | "fromhtml"
        | "otblrul" | "noextrasprl" | "wraptrsp" | "swpbdr" | "prcolbl" | "sprstsp" | "sprsspbf"
        | "sprsbsp" | "sprslnsp" | "sprstsm" | "nolead" | "nospaceforul" | "noultrlspc"
        | "noxlattoyen" | "expshrtn" | "dntblnsbdb" | "bdbfhdr" | "transbkgrd" | "oldas"
        | "oldcprops" | "oldpprops" | "oldtprops" | "oldsprops" | "subfontbysize" | "msmcap"
        | "brkfrm" | "nocolbal" | "msmincho" | "hwelev" | "alntblind" | "splytwnine" | "useltbaln"
        | "newtblstyruls" | "snaptogridincell" | "allowfieldendsel" | "wrppunct" | "asianbrkrule"
        | "nojkernpunct" | "nogrowautofit" | "htmautsp" | "viewnobound" | "relyonvml"
        | "ignoremixedcontent" | "saveinvalidxml" | "saveprevpict" | "showplaceholdtext"
        | "showxmlerrors" | "validatexml" | "donotembedsysfont" | "donotembedlingdata"
        | "donotshowmarkup" | "donotshowcomments" | "donotshowinsdel" | "donotshowprops"
        | "grfdocevents" | "wpjst" | "wpsp" | "notcvasp" | "notvatxbx" | "krnprsnet" | "cachedcolbal"
        | "nouicompat" | "nofeaturethrottle" | "felnbrelev" | "indrlsweleven" | "noafcnsttbl"
        | "afelev" | "utinl" | "usexform" | "noqfpromote" | "rempersonalinfo" | "remdttm"
        | "linkstyles" | "nextfile" | "template" | "muser" | "lnbrkrule" | "usenormstyforlist"
        | "dolock" | "ksulang" | "plytwnine" | "toplinepunct" | "lastrowband" | "sprsslnsp"
        | "crenderrors" | "sxnbreak" | "ftnalt"
        | "notabind" | "srauth" | "srdate" | "horzsect" | "vertsect" | "twoonone" | "bookfold"
        | "bookfoldrev" | "bookfoldsheets" | "cts" | "ogutter" | "jis" | "jsksu" | "forceupgrade"
        | "nocompatoptions" | "nolnhtadjtbl" | "notbrkcnstfrctbl" | "oldlinewrap" | "noindnmbrts"
        | "nocxsptable" | "spltpgpar" | "urtf")
}

/// Groups that hold something other than document text even without `\*`, or
/// that stand for a single thing.
#[rustfmt::skip]
pub(crate) fn is_destination(name: &str) -> bool {
    is_header_group(name) || matches!(name,
        "pict" | "object" | "nonshppict" | "nonesttables" | "tc" | "tcn" | "xe" | "rxe" | "txe"
        | "annotation" | "do" | "private" | "objdata" | "macpict" | "fldinst" | "datafield"
        | "bkmkstart" | "bkmkend" | "mmath" | "template" | "comment" | "pntxta" | "pntxtb"
        | "shpgrp" | "ptablnone" | "ptabldot" | "ptablminus" | "ptabluscore" | "ptablmdot"
        | "pmartabql" | "pmartabqc" | "pmartabqr" | "pindtabql" | "pindtabqc" | "pindtabqr")
}

/// Destinations that belong to the header or the document properties.
#[rustfmt::skip]
fn is_header_group(name: &str) -> bool {
    matches!(name,
        "fonttbl" | "filetbl" | "colortbl" | "stylesheet" | "listtable" | "listoverridetable"
        | "revtbl" | "rsidtbl" | "info" | "header" | "headerl" | "headerr" | "headerf" | "footer"
        | "footerl" | "footerr" | "footerf" | "ftnsep" | "ftnsepc" | "ftncn" | "aftnsep"
        | "aftnsepc" | "aftncn")
}

/// Whether a group met before any document text is part of the prolog.
/// `ignorable` says the group is marked `\*`.
#[rustfmt::skip]
pub(crate) fn belongs_to_prolog(name: &str, ignorable: bool) -> bool {
    is_header_group(name) || ignorable && !is_destination(name) && !matches!(name,
        "shppict" | "atnid" | "atnauthor" | "atntime" | "atnicn" | "atnref" | "atndate"
        | "atnparent" | "atrfstart" | "atrfend" | "nesttableprops" | "protstart" | "protend"
        | "mvfmf" | "mvfml" | "mvtof" | "mvtol" | "mvfbookmarkstart" | "mvfbookmarkend"
        | "mvtbookmarkstart" | "mvtbookmarkend" | "xmlopen" | "xmlclose" | "factoidname" | "moMath"
        | "moMathPara" | "bxe" | "ixe" | "background" | "shpinst" | "picprop" | "objclass"
        | "objname")
}

/// Whether a raw piece of a paragraph shows as text or a picture, so that
/// character formatting applies to it.
pub(crate) fn raw_is_formatted(rtf: &str) -> bool {
    if rtf.starts_with("\\'") || rtf.starts_with("\\u-") {
        return true;
    }
    let name = group_name(rtf);
    match rtf.starts_with('{') {
        true => group_is_formatted(name),
        false => scope(name) == Scope::Generated,
    }
}

/// Whether a raw piece of a paragraph is a word that could mean anything. Such
/// a word stands outside of all formatting: in a group it would be limited to
/// the group.
pub(crate) fn raw_is_unknown_word(rtf: &str) -> bool {
    let name = group_name(rtf);
    rtf.starts_with('\\') && !name.is_empty() && scope(name) == Scope::Unknown
}

pub(crate) fn group_is_formatted(name: &str) -> bool {
    matches!(
        name,
        "pict" | "shppict" | "object" | "field" | "shp" | "shpgrp" | "footnote"
            // Bytes that could not be decoded, with their font.
            | "f"
    )
}

/// The first control word of `rtf`, looking past `{` and `\*`.
pub(crate) fn group_name(rtf: &str) -> &str {
    let rtf = rtf.strip_prefix('{').unwrap_or(rtf);
    let rtf = rtf.strip_prefix("\\*").unwrap_or(rtf).trim_start();
    let rtf = rtf.strip_prefix('\\').unwrap_or("");
    let end = rtf
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rtf.len());
    &rtf[..end]
}
