//! Ergonomic authoring helpers over [`crate::DocModel`].

use crate::model::{
    AuthoredComment, AuthoredContentControl, AuthoredRevision, Cell, Chart, DocModel, Image,
    Paragraph, ParagraphStyle, Table,
};
use crate::RevisionKind;

/// Thin builder for a paragraph with runs and paragraph-level layout.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParagraphBuilder {
    paragraph: Paragraph,
}

impl ParagraphBuilder {
    /// Finish and return the paragraph.
    pub fn build(self) -> Paragraph {
        self.paragraph
    }
}

impl From<ParagraphBuilder> for Paragraph {
    fn from(builder: ParagraphBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for a paragraph style definition.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParagraphStyleBuilder {
    style: ParagraphStyle,
}

impl ParagraphStyleBuilder {
    /// Finish and return the style definition.
    pub fn build(self) -> ParagraphStyle {
        self.style
    }
}

impl From<ParagraphStyleBuilder> for ParagraphStyle {
    fn from(builder: ParagraphStyleBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for a generated Word comment body and metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommentBuilder {
    comment: AuthoredComment,
}

impl CommentBuilder {
    /// Finish and return the generated comment metadata.
    pub fn build(self) -> AuthoredComment {
        self.comment
    }
}

impl From<CommentBuilder> for AuthoredComment {
    fn from(builder: CommentBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for generated tracked insertion/deletion metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionBuilder {
    revision: AuthoredRevision,
}

impl RevisionBuilder {
    /// Start a generated tracked insertion.
    pub fn insertion() -> Self {
        Self {
            revision: AuthoredRevision {
                kind: RevisionKind::Insertion,
                ..AuthoredRevision::default()
            },
        }
    }

    /// Finish and return the generated revision metadata.
    pub fn build(self) -> AuthoredRevision {
        self.revision
    }
}

impl Default for RevisionBuilder {
    fn default() -> Self {
        Self::insertion()
    }
}

impl From<RevisionBuilder> for AuthoredRevision {
    fn from(builder: RevisionBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for generated plain text content-control metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContentControlBuilder {
    control: AuthoredContentControl,
}

impl ContentControlBuilder {
    /// Finish and return the generated content-control metadata.
    pub fn build(self) -> AuthoredContentControl {
        self.control
    }
}

impl From<ContentControlBuilder> for AuthoredContentControl {
    fn from(builder: ContentControlBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for a table cell with block content and layout metadata.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CellBuilder {
    cell: Cell,
}

impl CellBuilder {
    /// Finish and return the cell.
    pub fn build(self) -> Cell {
        self.cell
    }
}

impl From<CellBuilder> for Cell {
    fn from(builder: CellBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for an embedded [`Image`] block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageBuilder {
    image: Image,
}

impl ImageBuilder {
    /// Finish and return the image.
    pub fn build(self) -> Image {
        self.image
    }
}

impl From<ImageBuilder> for Image {
    fn from(builder: ImageBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for a block-level [`Chart`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChartBuilder {
    chart: Chart,
}

impl ChartBuilder {
    /// Finish and return the chart.
    pub fn build(self) -> Chart {
        self.chart
    }
}

impl From<ChartBuilder> for Chart {
    fn from(builder: ChartBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for rich [`Table`] values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableBuilder {
    table: Table,
}

impl TableBuilder {
    /// Finish and return the table.
    pub fn build(mut self) -> Table {
        for row in self.table.rows.iter_mut().take(self.table.header_rows) {
            for cell in &mut row.cells {
                cell.is_header = true;
            }
        }
        self.table
    }
}

impl From<TableBuilder> for Table {
    fn from(builder: TableBuilder) -> Self {
        builder.build()
    }
}

/// Thin builder for creating a [`DocModel`] without filling every struct field by
/// hand.
///
/// This is an authoring convenience only: it creates a fresh semantic model for
/// [`crate::write_docx`] / [`crate::try_write_docx`]. It does not preserve an
/// existing `.docx` package; use [`crate::Document`] preservation edit APIs for
/// that.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocBuilder {
    model: DocModel,
}

impl DocBuilder {
    /// Finish and return the model.
    pub fn build(self) -> DocModel {
        self.model
    }
}

impl From<DocBuilder> for DocModel {
    fn from(builder: DocBuilder) -> Self {
        builder.build()
    }
}
