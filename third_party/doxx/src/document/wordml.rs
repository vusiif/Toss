//! Reads the parts of WordprocessingML that the viewer shows.
//!
//! Derived from the reader of docx-rs 0.4.22 (MIT, see LICENSE-docx-rs).
//! Elements are matched by local name wherever they occur, so containers the
//! viewer does not know, such as `w:hyperlink`, `w:ins` and `w:sdt`, show their
//! contents.

use super::parsing::equation::EquationInfo;
use anyhow::{bail, ensure, Result};
use quick_xml::escape::{resolve_predefined_entity, unescape};
use quick_xml::events::{BytesStart, Event as XmlEvent};
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, XmlVersion};

/// The readers below are recursive. Real documents stay far under this depth.
const MAX_DEPTH: usize = 256;

#[derive(Default)]
pub(crate) struct Document {
    pub children: Vec<DocumentChild>,
}

pub(crate) enum DocumentChild {
    Paragraph(Paragraph),
    Table(Table),
}

#[derive(Default)]
pub(crate) struct Paragraph {
    pub style: Option<String>,
    pub numbering: Option<NumberingProperty>,
    pub runs: Vec<Run>,
}

pub(crate) struct NumberingProperty {
    pub id: Option<usize>,
    pub level: Option<usize>,
}

#[derive(Default)]
pub(crate) struct Run {
    pub property: RunProperty,
    pub children: Vec<RunChild>,
}

#[derive(Default)]
pub(crate) struct RunProperty {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<String>,
}

pub(crate) enum RunChild {
    Text(String),
    Break,
    Tab,
    Drawing(Option<DrawingData>),
    Equation(EquationInfo),
}

pub(crate) enum DrawingData {
    Pic(Pic),
    TextBox(Vec<Paragraph>),
}

#[derive(Default)]
pub(crate) struct Pic {
    pub id: String,
    /// Width and height in EMU.
    pub size: (u32, u32),
}

/// Rows of cells.
pub(crate) struct Table {
    pub rows: Vec<Vec<Vec<CellContent>>>,
}

pub(crate) enum CellContent {
    Paragraph(Paragraph),
    Table(Table),
}

#[derive(Default)]
pub(crate) struct Numberings {
    pub abstract_nums: Vec<AbstractNumbering>,
    pub nums: Vec<Numbering>,
}

pub(crate) struct AbstractNumbering {
    pub id: usize,
    pub levels: Vec<Level>,
}

pub(crate) struct Level {
    pub level: usize,
    pub start: usize,
    pub format: String,
}

pub(crate) struct Numbering {
    pub id: usize,
    pub abstract_num_id: usize,
    /// Level and the number it starts at.
    pub start_overrides: Vec<(usize, usize)>,
}

impl Document {
    /// `equations` holds every `m:oMath` of `xml` in document order.
    pub fn parse(xml: &str, equations: Vec<EquationInfo>) -> Result<Self> {
        let mut r = Reader::new(xml);
        r.equations = equations;
        let mut children = Vec::new();
        while let Some(event) = r.next()? {
            if let Event::Start(e) = event {
                match local(&e) {
                    "p" => children.push(DocumentChild::Paragraph(r.paragraph()?)),
                    "tbl" => children.push(DocumentChild::Table(r.table()?)),
                    "oMath" => children.push(DocumentChild::Paragraph(Paragraph {
                        runs: vec![r.equation()?],
                        ..Default::default()
                    })),
                    "sdtPr" | "sectPr" => r.skip()?,
                    _ => {}
                }
            }
        }
        Ok(Self { children })
    }
}

impl Numberings {
    pub fn parse(xml: &str) -> Result<Self> {
        let mut r = Reader::new(xml);
        let mut numberings = Self::default();
        while let Some(event) = r.next()? {
            if let Event::Start(e) = event {
                match local(&e) {
                    "abstractNum" => {
                        let id = number(&e, "abstractNumId")?;
                        numberings.abstract_nums.push(r.abstract_numbering(id)?);
                    }
                    "num" => {
                        let id = number(&e, "numId")?;
                        numberings.nums.push(r.numbering(id)?);
                    }
                    _ => {}
                }
            }
        }
        Ok(numberings)
    }
}

enum Event<'a> {
    Start(BytesStart<'a>),
    /// The local name.
    End(String),
    Text(String),
}

/// Checks the XML while reading it. Any error ends the whole parse, so the
/// loops below cannot wait for an end tag that never comes.
struct Reader<'a> {
    xml: NsReader<&'a [u8]>,
    depth: usize,
    roots: usize,
    equations: Vec<EquationInfo>,
    /// How many `m:oMath` start tags have been read, skipped ones included.
    equations_read: usize,
}

impl<'a> Reader<'a> {
    fn new(xml: &'a str) -> Self {
        let mut xml = NsReader::from_str(xml);
        xml.config_mut().expand_empty_elements = true;
        Self {
            xml,
            depth: 0,
            roots: 0,
            equations: Vec::new(),
            equations_read: 0,
        }
    }

    fn next(&mut self) -> Result<Option<Event<'a>>> {
        loop {
            return Ok(Some(match self.xml.read_event()? {
                XmlEvent::Start(element) => {
                    self.check_names_and_values(&element)?;
                    self.roots += usize::from(self.depth == 0);
                    self.depth += 1;
                    self.equations_read += usize::from(element.name().as_ref() == "m:oMath");
                    ensure!(self.depth <= MAX_DEPTH, "elements are nested too deeply");
                    Event::Start(element)
                }
                XmlEvent::End(element) => {
                    self.depth -= 1;
                    Event::End(element.local_name().as_ref().to_owned())
                }
                XmlEvent::Text(text) => {
                    Event::Text(text.xml_content(XmlVersion::Implicit1_0).into_owned())
                }
                XmlEvent::CData(text) => {
                    Event::Text(text.xml_content(XmlVersion::Implicit1_0).into_owned())
                }
                XmlEvent::GeneralRef(name) => {
                    Event::Text(if let Some(c) = name.resolve_char_ref()? {
                        c.into()
                    } else if let Some(text) = resolve_predefined_entity(name.as_ref()) {
                        text.to_owned()
                    } else {
                        bail!("unknown entity {:?}", name.as_ref());
                    })
                }
                XmlEvent::Eof => {
                    ensure!(
                        self.depth == 0 && self.roots == 1,
                        "unexpected end of the document"
                    );
                    return Ok(None);
                }
                _ => continue,
            }));
        }
    }

    fn check_names_and_values(&self, element: &BytesStart) -> Result<()> {
        let known = |namespace| !matches!(namespace, ResolveResult::Unknown(_));
        let names = self.xml.resolver();
        let mut bound = known(names.resolve_element(element.name()).0);
        for attribute in element.attributes() {
            let attribute = attribute?;
            bound &= known(names.resolve_attribute(attribute.key).0);
            if attribute.value.contains('&') {
                unescape(&attribute.value)?;
            }
        }
        ensure!(bound, "undeclared namespace prefix");
        Ok(())
    }

    /// The next event inside `parent`, whose start tag has been read.
    fn next_in(&mut self, parent: &str) -> Result<Option<Event<'a>>> {
        match self.next()? {
            Some(Event::End(name)) if name == parent => Ok(None),
            Some(event) => Ok(Some(event)),
            None => bail!("missing end of {parent}"),
        }
    }

    /// Skip the rest of the element whose start tag was read last.
    fn skip(&mut self) -> Result<()> {
        let outside = self.depth - 1;
        while self.depth > outside {
            self.next()?;
        }
        Ok(())
    }

    fn paragraph(&mut self) -> Result<Paragraph> {
        let mut paragraph = Paragraph::default();
        while let Some(event) = self.next_in("p")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "r" => paragraph.runs.push(self.run()?),
                "oMath" => paragraph.runs.push(self.equation()?),
                "pPr" => (paragraph.style, paragraph.numbering) = self.paragraph_property()?,
                "del" | "moveFrom" | "sdtPr" => self.skip()?,
                _ => {}
            }
        }
        Ok(paragraph)
    }

    /// A run with only the equation whose start tag was read last.
    fn equation(&mut self) -> Result<Run> {
        let index = self.equations_read.wrapping_sub(1);
        self.skip()?;
        let equation = self.equations.get(index).filter(|e| !e.latex.is_empty());
        Ok(Run {
            children: equation
                .cloned()
                .map(RunChild::Equation)
                .into_iter()
                .collect(),
            ..Default::default()
        })
    }

    fn paragraph_property(&mut self) -> Result<(Option<String>, Option<NumberingProperty>)> {
        let (mut style, mut numbering) = (None, None);
        while let Some(event) = self.next_in("pPr")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "pStyle" => style = value(&e)?,
                "numPr" => numbering = self.numbering_property()?.or(numbering),
                "rPr" | "pPrChange" | "sectPr" => self.skip()?,
                _ => {}
            }
        }
        Ok((style, numbering))
    }

    /// `None` when a number in it is invalid.
    fn numbering_property(&mut self) -> Result<Option<NumberingProperty>> {
        let mut property = NumberingProperty {
            id: None,
            level: None,
        };
        let mut valid = true;
        while let Some(event) = self.next_in("numPr")? {
            let Event::Start(e) = event else { continue };
            let field = match local(&e) {
                "ilvl" => &mut property.level,
                "numId" => &mut property.id,
                _ => continue,
            };
            *field = value(&e)?.and_then(|v| v.parse().ok());
            valid &= field.is_some();
        }
        Ok(valid.then_some(property))
    }

    fn run(&mut self) -> Result<Run> {
        let mut run = Run::default();
        let mut in_text = false;
        while let Some(event) = self.next_in("r")? {
            match event {
                Event::Start(e) => match (prefix(&e).as_str(), local(&e)) {
                    ("w", "rPr") => run.property = self.run_property()?,
                    ("w", "t") => in_text = true,
                    ("w", "delText") => in_text = false,
                    ("w", "tab") => run.children.push(RunChild::Tab),
                    ("w", "br") => run.children.push(RunChild::Break),
                    ("w", "drawing") => run.children.push(RunChild::Drawing(self.drawing()?)),
                    ("w", "rPrChange") | ("mc", "Fallback") | ("v", "shape") => self.skip()?,
                    _ => {}
                },
                Event::End(name) => in_text &= !matches!(name.as_str(), "t" | "delText"),
                Event::Text(text) if in_text => {
                    run.children.push(RunChild::Text(text.replace('\n', "")));
                }
                Event::Text(_) => {}
            }
        }
        Ok(run)
    }

    fn run_property(&mut self) -> Result<RunProperty> {
        let mut property = RunProperty::default();
        while let Some(event) = self.next_in("rPr")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "b" => property.bold = is_on(&e)?,
                "i" => property.italic = is_on(&e)?,
                "u" => property.underline = value(&e)?.as_deref() != Some("none"),
                "strike" | "dstrike" => property.strike |= is_on(&e)?,
                "color" => {
                    property.color = Some(attribute(&e, "val")?.unwrap_or_else(|| "auto".into()))
                }
                "rPrChange" => self.skip()?,
                _ => {}
            }
        }
        Ok(property)
    }

    fn drawing(&mut self) -> Result<Option<DrawingData>> {
        let mut data = None;
        while let Some(event) = self.next_in("drawing")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "pic" => data = Some(DrawingData::Pic(self.pic()?)),
                "txbx" => data = Some(DrawingData::TextBox(self.text_box()?)),
                _ => {}
            }
        }
        Ok(data)
    }

    fn pic(&mut self) -> Result<Pic> {
        let mut pic = Pic::default();
        while let Some(event) = self.next_in("pic")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "blip" => {
                    if let Some(id) = attribute(&e, "embed")? {
                        pic.id = id;
                    }
                }
                "ext" => {
                    let side = |name| {
                        anyhow::Ok(
                            attribute(&e, name)?
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(0),
                        )
                    };
                    pic.size = (side("cx")?, side("cy")?);
                }
                _ => {}
            }
        }
        Ok(pic)
    }

    fn text_box(&mut self) -> Result<Vec<Paragraph>> {
        let mut paragraphs = Vec::new();
        while let Some(event) = self.next_in("txbx")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "p" => paragraphs.push(self.paragraph()?),
                "tbl" | "sdtPr" => self.skip()?,
                _ => {}
            }
        }
        Ok(paragraphs)
    }

    fn table(&mut self) -> Result<Table> {
        let mut rows = Vec::new();
        while let Some(event) = self.next_in("tbl")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "tr" => rows.push(self.table_row()?),
                "tblPr" | "tblGrid" | "sdtPr" => self.skip()?,
                _ => {}
            }
        }
        Ok(Table { rows })
    }

    fn table_row(&mut self) -> Result<Vec<Vec<CellContent>>> {
        let mut cells = Vec::new();
        while let Some(event) = self.next_in("tr")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "tc" => cells.push(self.cell_content()?),
                "trPr" | "sdtPr" => self.skip()?,
                _ => {}
            }
        }
        Ok(cells)
    }

    fn cell_content(&mut self) -> Result<Vec<CellContent>> {
        let mut content = Vec::new();
        while let Some(event) = self.next_in("tc")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "p" => content.push(CellContent::Paragraph(self.paragraph()?)),
                "tbl" => content.push(CellContent::Table(self.table()?)),
                "tcPr" | "sdtPr" => self.skip()?,
                _ => {}
            }
        }
        Ok(content)
    }

    fn abstract_numbering(&mut self, id: usize) -> Result<AbstractNumbering> {
        let mut levels = Vec::new();
        while let Some(event) = self.next_in("abstractNum")? {
            let Event::Start(e) = event else { continue };
            if local(&e) == "lvl" {
                let level = number(&e, "ilvl")?;
                levels.push(self.level(level)?);
            }
        }
        Ok(AbstractNumbering { id, levels })
    }

    fn level(&mut self, level: usize) -> Result<Level> {
        let mut result = Level {
            level,
            start: 0,
            format: "decimal".into(),
        };
        while let Some(event) = self.next_in("lvl")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "start" => result.start = value(&e)?.unwrap_or_default().parse()?,
                "numFmt" => result.format = value(&e)?.unwrap_or_default(),
                "pPr" | "rPr" => self.skip()?,
                _ => {}
            }
        }
        Ok(result)
    }

    fn numbering(&mut self, id: usize) -> Result<Numbering> {
        let mut numbering = Numbering {
            id,
            abstract_num_id: 0,
            start_overrides: Vec::new(),
        };
        let mut level = None;
        while let Some(event) = self.next_in("num")? {
            let Event::Start(e) = event else { continue };
            match local(&e) {
                "abstractNumId" => {
                    numbering.abstract_num_id = value(&e)?.unwrap_or_default().parse()?
                }
                "lvlOverride" => level = attribute(&e, "ilvl")?.and_then(|v| v.parse().ok()),
                "startOverride" => {
                    let start = value(&e)?.and_then(|v| v.parse().ok());
                    numbering.start_overrides.extend(level.zip(start));
                }
                "lvl" => self.skip()?,
                _ => {}
            }
        }
        Ok(numbering)
    }
}

fn local<'e>(element: &'e BytesStart) -> &'e str {
    let name = element.name().into_inner();
    name.split_once(':').map_or(name, |(_, local)| local)
}

fn prefix(element: &BytesStart) -> String {
    element
        .name()
        .prefix()
        .map_or_else(String::new, |prefix| prefix.as_ref().to_owned())
}

fn attribute(element: &BytesStart, name: &str) -> Result<Option<String>> {
    for attribute in element.attributes() {
        let attribute = attribute?;
        if attribute.key.local_name().as_ref() == name {
            let value = attribute.normalized_value(XmlVersion::Implicit1_0)?;
            return Ok(Some(value.into_owned()));
        }
    }
    Ok(None)
}

/// `w:val`
fn value(element: &BytesStart) -> Result<Option<String>> {
    attribute(element, "val")
}

/// Whether an on/off property such as `w:b` is on. It is when there is no value.
fn is_on(element: &BytesStart) -> Result<bool> {
    Ok(!matches!(
        value(element)?.as_deref(),
        Some("0" | "false" | "off")
    ))
}

/// Zero when the attribute is missing.
fn number(element: &BytesStart, name: &str) -> Result<usize> {
    Ok(attribute(element, name)?.map_or(Ok(0), |v| v.parse())?)
}
