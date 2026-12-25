//! Legacy Word (`.doc`) reader and DOCX writer, reduced from rwml 0.1.5 for Toss
//! and WorDF. See `ORIGIN.md` for what was kept.

#![forbid(unsafe_code)]

mod annotation;
mod assemble;
mod builder;
mod chpx;
mod clx;
mod docx;
mod error;
mod ffdata;
mod ffn;
mod fib;
mod image;
mod list;
mod model;
mod numfmt;
mod ole;
mod page_number;
mod papx;
mod stsh;
mod table;
mod text;
mod util;
mod write;

pub use annotation::{FieldKind, NoteKind, RevisionKind};
pub use error::{Error, Result};
pub use model::{
    Align, AuthoredComment, AuthoredContentControl, AuthoredNote, AuthoredRevision, Block, Cell,
    CellMargins, CharProps, Chart, ChartKind, ChartSeries, ChartShape, Color, CustomXmlItem,
    DocGrid, DocGridType, DocMeta, DocModel, DocSetup, FieldRole, FieldUnsupportedReason, Image,
    Indent, ListInfo, PageNumberFormat, PageSetup, ParaProps, Paragraph, ParagraphStyle, Row, Run,
    SectionBreakKind, SectionSetup, SourceRegion, SourceRegionKind, Spacing, Stats, Table,
    TableBorderColors, TableBorderSide, TableBorderSizes, TableBorderStyle, TableBorderStyles,
    TextDirection, VCell, VertAlign, WebExtensionTaskPane,
};

use fib::Fib;

/// Write the model as a `.docx` package.
pub fn try_write_docx(model: &DocModel) -> Result<Vec<u8>> {
    write::try_to_docx(model)
}

/// A parsed legacy Word document (`.doc`, OLE2/[MS-DOC]).
pub struct Document {
    state: Box<DocState>,
}

/// Legacy `.doc` state: decoded text plus the FIB and retained structures for
/// the lazy rich-model build.
struct DocState {
    /// Full render with reconstructed list autonumbers (used by `text()`).
    labeled: String,
    fib: Fib,
    // Retained for the lazy rich-model build ([`Document::model`]); none of this
    // is touched by the fast `text()` path.
    word: Vec<u8>,
    table: Vec<u8>,
    pieces: Vec<clx::Piece>,
    papx: papx::PapxTable,
    chpx: chpx::ChpxTable,
    prm1_patches: Vec<Option<chpx::PcdPrm1Patch>>,
    stylesheet: stsh::StyleSheet,
    lists: list::Lists,
    /// Font-name table (`SttbfFfn`), for resolving CHPX font indices to names.
    fonts: Vec<String>,
    /// The `Data` stream bytes (inline pictures and field operands), empty if absent.
    data: Vec<u8>,
    enc: &'static encoding_rs::Encoding,
}

fn doc_model_from_doc_state(state: &DocState) -> DocModel {
    let mut numberer = list::Numberer::new(&state.lists);
    assemble::build_model(
        assemble::BuildInputs {
            word: &state.word,
            table: &state.table,
            pieces: &state.pieces,
            enc: state.enc,
            papx: &state.papx,
            chpx: &state.chpx,
            prm1_patches: &state.prm1_patches,
            stylesheet: &state.stylesheet,
            data: &state.data,
            fonts: &state.fonts,
            fib: &state.fib,
        },
        &mut numberer,
    )
}

impl Document {
    /// Open and decode a legacy Word document. Input without the OLE2 magic
    /// (`D0CF11E0`) returns [`Error::NotOle2`].
    pub fn open(bytes: &[u8]) -> Result<Self> {
        if ole::is_ole2(bytes) {
            return Ok(Document {
                state: Box::new(DocState::open(bytes)?),
            });
        }
        Err(Error::NotOle2)
    }

    /// Build the rich document model: paragraphs, character runs, tables, lists,
    /// and fields. It is built on each call; [`Document::text`] never pays for it.
    pub fn model(&self) -> DocModel {
        doc_model_from_doc_state(&self.state)
    }

    /// Extract every embedded raster image (PNG/JPEG/GIF) with its bytes, in
    /// reading order — the equivalent of POI's `PicturesTable.getAllPictures()`.
    pub fn images(&self) -> Vec<Image> {
        fn walk(blocks: &[Block], out: &mut Vec<Image>) {
            for b in blocks {
                match b {
                    Block::Paragraph(p) => {
                        for r in &p.runs {
                            if let Some(img) = &r.image {
                                if img.bytes.is_some() {
                                    out.push(img.clone());
                                }
                            }
                        }
                    }
                    Block::Image(img) if img.bytes.is_some() => out.push(img.clone()),
                    Block::Chart(_) | Block::PageBreak | Block::SectionBreak(_) => {}
                    Block::Table(t) => {
                        for row in &t.rows {
                            for c in &row.cells {
                                walk(&c.blocks, out);
                            }
                        }
                    }
                    Block::Image(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.model().blocks, &mut out);
        out
    }

    /// Normalized plain text of the entire document (all sub-documents), with
    /// reconstructed list autonumbers.
    pub fn text(&self) -> String {
        text::finalize(&self.state.labeled)
    }

    /// Total character count: the FIB CP space across all sub-documents.
    pub fn char_count(&self) -> usize {
        self.state.fib.total_cp()
    }

    /// `true` if a `.doc` is "complex" (fast-saved).
    pub fn is_complex(&self) -> bool {
        self.state.fib.complex
    }
}

impl DocState {
    /// Open and decode a legacy `.doc` from its raw OLE2 bytes.
    fn open(bytes: &[u8]) -> Result<Self> {
        let mut container = ole::Container::open(bytes)?;
        let word = container.required("WordDocument")?;
        let fib = Fib::parse(&word)?;

        // Refuse encrypted/obfuscated docs (catdoc/POI behaviour) rather than
        // indexing scrambled bytes.
        if fib.encrypted {
            return Err(Error::Encrypted {
                obfuscated: fib.obfuscated,
            });
        }
        // Pre-Word-97 (Word 6/95) has an all-8-bit text model and a different
        // FIB/piece-table layout; route those to a fallback extractor.
        if fib.nfib < 0x00C1 {
            return Err(Error::UnsupportedVersion(fib.nfib));
        }

        // Prefer the table stream the FIB selects; fall back to the other since
        // some writers emit only one.
        let table = container
            .stream(fib.table_stream())?
            .or(container.stream(if fib.which_table_stream_one {
                "0Table"
            } else {
                "1Table"
            })?)
            .ok_or(Error::MissingStream("0Table/1Table"))?;

        let end = fib.fc_clx.saturating_add(fib.lcb_clx).min(table.len());
        let clx = table
            .get(fib.fc_clx..end)
            .ok_or_else(|| Error::PieceTable("CLX out of table bounds".into()))?;

        let clx::ParsedClx { pieces, prcs } = clx::parse(clx)?;
        if pieces.is_empty() {
            return Err(Error::PieceTable("empty piece table".into()));
        }
        let prm1_patches = chpx::compile_pcd_prm1_patches(&prcs);

        // Paragraph properties (best-effort) for table reconstruction; an empty
        // table degrades gracefully to plain-paragraph rendering.
        let papx = papx::parse(&word, &table, fib.fc_plcf_bte_papx, fib.lcb_plcf_bte_papx);
        // Character properties (bold/italic/…) for the rich model; unused by text().
        let chpx = chpx::parse(&word, &table, fib.fc_plcf_bte_chpx, fib.lcb_plcf_bte_chpx);
        // Style sheet (heading levels, style names) for the rich model.
        let stylesheet = stsh::StyleSheet::parse(&table, fib.fc_stshf, fib.lcb_stshf);
        // Font-name table, for resolving CHPX font indices to family names.
        let fonts = ffn::parse(&table, fib.fc_sttbf_ffn, fib.lcb_sttbf_ffn);
        // The Data stream holds inline pictures and binary field operands.
        let data = container.stream("Data")?.unwrap_or_default();
        // List tables for autonumber reconstruction.
        let lists = list::parse(
            &table,
            fib.fc_plf_lst,
            fib.lcb_plf_lst,
            fib.fc_plf_lfo,
            fib.lcb_plf_lfo,
        );

        let enc = text::encoding_for_codepage(fib.ansi_codepage());
        let decoded = {
            let mut numberer = list::Numberer::new(&lists);
            text::decode_pieces(&word, &pieces, enc, &papx, &mut numberer)
        };
        Ok(DocState {
            labeled: decoded.labeled,
            fib,
            word,
            table,
            pieces,
            papx,
            chpx,
            prm1_patches,
            stylesheet,
            lists,
            fonts,
            data,
            enc,
        })
    }
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("char_count", &self.char_count())
            .field("is_complex", &self.is_complex())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    /// As [`synth_doc`] but with explicit `nFib`, `lid`, and extra FIB flag bits.
    fn synth_doc_ex(
        text_utf16: &str,
        ansi_tail: &str,
        nfib: u16,
        lid: u16,
        extra_flags: u16,
    ) -> Vec<u8> {
        let ccp_text = (text_utf16.chars().count() + ansi_tail.chars().count()) as u32;
        synth_doc_with_ccp(
            text_utf16,
            ansi_tail,
            nfib,
            lid,
            extra_flags,
            [ccp_text, 0, 0, 0, 0, 0],
        )
    }

    /// As [`synth_doc_ex`] but with explicit FIB `ccpText`, `ccpFtn`,
    /// `ccpHdd`, `ccpAtn`, `ccpEdn`, and `ccpTxbx` counts.
    fn synth_doc_with_ccp(
        text_utf16: &str,
        ansi_tail: &str,
        nfib: u16,
        lid: u16,
        extra_flags: u16,
        ccp: [u32; 6],
    ) -> Vec<u8> {
        synth_doc_with_ccp_and_plcfhdd(text_utf16, ansi_tail, nfib, lid, extra_flags, ccp, None)
    }

    fn synth_doc_with_ccp_and_plcfhdd(
        text_utf16: &str,
        ansi_tail: &str,
        nfib: u16,
        lid: u16,
        extra_flags: u16,
        ccp: [u32; 6],
        plcf_hdd_cps: Option<&[u32]>,
    ) -> Vec<u8> {
        synth_doc_with_ccp_and_tables(
            text_utf16,
            ansi_tail,
            nfib,
            lid,
            extra_flags,
            ccp,
            SyntheticDocTables {
                plcf_hdd_cps,
                ..SyntheticDocTables::default()
            },
        )
    }

    #[derive(Default)]
    struct SyntheticDocTables<'a> {
        data: Option<&'a [u8]>,
        stylesheet: Option<&'a [u8]>,
        plcf_hdd_cps: Option<&'a [u32]>,
        plcf_sed_cps: Option<&'a [u32]>,
        plcf_sed_sepx_grpprls: Option<&'a [&'a [u8]]>,
        plcf_sed_lcb_override: Option<u32>,
        annotation_refs: Option<&'a [(&'a str, u16)]>,
        annotation_owners: Option<&'a [&'a str]>,
        owner_lcb_override: Option<u32>,
        footnote_ref_cps: Option<&'a [u32]>,
        footnote_ref_lcb_override: Option<u32>,
        endnote_ref_cps: Option<&'a [u32]>,
        endnote_ref_lcb_override: Option<u32>,
        shape_anchor_cps: Option<&'a [u32]>,
        shape_anchor_lcb_override: Option<u32>,
        prcs: Option<&'a [&'a [u8]]>,
        piece_prms: [u16; 2],
        chpx_runs: Option<&'a [SyntheticChpxRun]>,
        papx_runs: Option<&'a [SyntheticPapxRun]>,
        list_definition: Option<(&'a [u8], &'a [u8])>,
        list_overrides: Option<&'a [u8]>,
    }

    struct SyntheticChpxRun {
        cp_lim: u32,
        grpprl: Vec<u8>,
    }

    struct SyntheticPapxRun {
        cp_lim: u32,
        grpprl: Vec<u8>,
    }

    fn synth_doc_with_ccp_and_tables(
        text_utf16: &str,
        ansi_tail: &str,
        nfib: u16,
        lid: u16,
        extra_flags: u16,
        ccp: [u32; 6],
        tables: SyntheticDocTables<'_>,
    ) -> Vec<u8> {
        // --- WordDocument stream ---
        let mut word = vec![0u8; 0x200];
        word[0] = 0xEC; // wIdent 0xA5EC
        word[1] = 0xA5;
        word[2..4].copy_from_slice(&nfib.to_le_bytes());
        // flags @ 0x0A: fWhichTblStm (bit 9) set -> use 1Table, plus extras.
        word[0x0A..0x0C].copy_from_slice(&(0x0200u16 | extra_flags).to_le_bytes());
        word[0x14..0x16].copy_from_slice(&lid.to_le_bytes());
        // csw @ 32 = 14, cslw @ 34+28 = 22 (standard Word 97 layout).
        word[32] = 14;
        word[34 + 28] = 22;
        let rglw = 34 + 28 + 2;
        let fclcb = rglw + 22 * 4 + 2;
        word.resize(fclcb + 75 * 8, 0);
        // Character counts partitioning the CP stream by subdocument.
        for (idx, count) in [
            (3usize, ccp[0]),
            (4, ccp[1]),
            (5, ccp[2]),
            (7, ccp[3]),
            (8, ccp[4]),
            (9, ccp[5]),
        ] {
            word[rglw + idx * 4..rglw + idx * 4 + 4].copy_from_slice(&count.to_le_bytes());
        }

        // Piece 1 text (UTF-16LE) at offset 0x200; piece 2 (cp1252) right after.
        let utf16: Vec<u8> = text_utf16
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let fc1 = word.len();
        word.extend_from_slice(&utf16);
        let fc2 = word.len();
        word.extend_from_slice(ansi_tail.as_bytes());
        let sepx_offsets: Vec<i32> = tables
            .plcf_sed_sepx_grpprls
            .unwrap_or_default()
            .iter()
            .map(|grpprl| {
                let offset = i32::try_from(word.len()).expect("synthetic SEPX offset fits i32");
                let cb = i16::try_from(grpprl.len()).expect("synthetic SEPX fits i16");
                word.extend_from_slice(&cb.to_le_bytes());
                word.extend_from_slice(grpprl);
                offset
            })
            .collect();

        // --- 1Table stream: CLX = Pcdt(0x02) + lcb + PlcPcd(2 pieces) ---
        let cch1 = text_utf16.encode_utf16().count() as u32;
        let cch2 = ansi_tail.len() as u32;
        let mut plc = Vec::new();
        // CPs: [0, cch1, cch1+cch2]
        plc.extend_from_slice(&0u32.to_le_bytes());
        plc.extend_from_slice(&cch1.to_le_bytes());
        plc.extend_from_slice(&(cch1 + cch2).to_le_bytes());
        // PCD 1: uncompressed, fc = fc1
        plc.extend_from_slice(&0u16.to_le_bytes());
        plc.extend_from_slice(&(fc1 as u32).to_le_bytes());
        plc.extend_from_slice(&tables.piece_prms[0].to_le_bytes());
        // PCD 2: compressed, FcCompressed = bit30 | (fc2*2)
        plc.extend_from_slice(&0u16.to_le_bytes());
        plc.extend_from_slice(&(0x4000_0000u32 | (fc2 as u32 * 2)).to_le_bytes());
        plc.extend_from_slice(&tables.piece_prms[1].to_le_bytes());

        let mut clx = Vec::new();
        for grpprl in tables.prcs.unwrap_or_default() {
            assert!(grpprl.len() <= 0x3FA2);
            clx.push(0x01);
            clx.extend_from_slice(&(grpprl.len() as i16).to_le_bytes());
            clx.extend_from_slice(grpprl);
        }
        clx.push(0x02);
        clx.extend_from_slice(&(plc.len() as u32).to_le_bytes());
        clx.extend_from_slice(&plc);

        if let Some(stylesheet) = tables.stylesheet {
            let offset = clx.len() as u32;
            clx.extend_from_slice(stylesheet);
            word[fclcb + 8..fclcb + 12].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 12..fclcb + 16].copy_from_slice(&(stylesheet.len() as u32).to_le_bytes());
        }
        let plcf_hdd_offset = clx.len() as u32;
        if let Some(cps) = tables.plcf_hdd_cps {
            for cp in cps {
                clx.extend_from_slice(&cp.to_le_bytes());
            }
            word[fclcb + 11 * 8..fclcb + 11 * 8 + 4]
                .copy_from_slice(&plcf_hdd_offset.to_le_bytes());
            word[fclcb + 11 * 8 + 4..fclcb + 11 * 8 + 8]
                .copy_from_slice(&((cps.len() as u32) * 4).to_le_bytes());
        }

        if let Some(cps) = tables.plcf_sed_cps {
            let (offset, lcb) = append_plcf_sed(
                &mut clx,
                cps,
                (!sepx_offsets.is_empty()).then_some(sepx_offsets.as_slice()),
                tables.plcf_sed_lcb_override,
            );
            word[fclcb + 6 * 8..fclcb + 6 * 8 + 4].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 6 * 8 + 4..fclcb + 6 * 8 + 8].copy_from_slice(&lcb.to_le_bytes());
        }

        if let Some(refs) = tables.annotation_refs {
            let plcfand_ref_offset = clx.len() as u32;
            for cp in 0..=refs.len() as u32 {
                clx.extend_from_slice(&cp.to_le_bytes());
            }
            for (initials, ibst) in refs {
                push_lpx_char_buffer9(&mut clx, initials);
                clx.extend_from_slice(&ibst.to_le_bytes());
                clx.extend_from_slice(&0u16.to_le_bytes());
                clx.extend_from_slice(&0u16.to_le_bytes());
                clx.extend_from_slice(&0i32.to_le_bytes());
            }
            let plcfand_ref_lcb = (refs.len() * 34 + 4) as u32;
            word[fclcb + 4 * 8..fclcb + 4 * 8 + 4]
                .copy_from_slice(&plcfand_ref_offset.to_le_bytes());
            word[fclcb + 4 * 8 + 4..fclcb + 4 * 8 + 8]
                .copy_from_slice(&plcfand_ref_lcb.to_le_bytes());
        }

        if let Some(refs) = tables.footnote_ref_cps {
            let (offset, lcb) = append_plc_with_u16_records(
                &mut clx,
                refs,
                ccp[0],
                tables.footnote_ref_lcb_override,
            );
            word[fclcb + 2 * 8..fclcb + 2 * 8 + 4].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 2 * 8 + 4..fclcb + 2 * 8 + 8].copy_from_slice(&lcb.to_le_bytes());
        }

        if let Some(refs) = tables.endnote_ref_cps {
            let (offset, lcb) = append_plc_with_u16_records(
                &mut clx,
                refs,
                ccp[0],
                tables.endnote_ref_lcb_override,
            );
            word[fclcb + 46 * 8..fclcb + 46 * 8 + 4].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 46 * 8 + 4..fclcb + 46 * 8 + 8].copy_from_slice(&lcb.to_le_bytes());
        }

        if let Some(refs) = tables.shape_anchor_cps {
            let (offset, lcb) = append_plc_with_spa_records(
                &mut clx,
                refs,
                ccp[0],
                tables.shape_anchor_lcb_override,
            );
            word[fclcb + 40 * 8..fclcb + 40 * 8 + 4].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 40 * 8 + 4..fclcb + 40 * 8 + 8].copy_from_slice(&lcb.to_le_bytes());
        }

        if let Some(owners) = tables.annotation_owners {
            let owners_offset = clx.len() as u32;
            for owner in owners {
                push_xst(&mut clx, owner);
            }
            let owners_lcb = tables
                .owner_lcb_override
                .unwrap_or(clx.len() as u32 - owners_offset);
            word[fclcb + 36 * 8..fclcb + 36 * 8 + 4].copy_from_slice(&owners_offset.to_le_bytes());
            word[fclcb + 36 * 8 + 4..fclcb + 36 * 8 + 8].copy_from_slice(&owners_lcb.to_le_bytes());
        }

        if let Some(runs) = tables.chpx_runs {
            let (offset, lcb) = append_synthetic_chpx(&mut word, &mut clx, fc1, runs);
            word[fclcb + 12 * 8..fclcb + 12 * 8 + 4].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 12 * 8 + 4..fclcb + 12 * 8 + 8].copy_from_slice(&lcb.to_le_bytes());
        }

        if let Some(runs) = tables.papx_runs {
            let (offset, lcb) = append_synthetic_papx(&mut word, &mut clx, fc1, runs);
            word[fclcb + 13 * 8..fclcb + 13 * 8 + 4].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 13 * 8 + 4..fclcb + 13 * 8 + 8].copy_from_slice(&lcb.to_le_bytes());
        }

        if let Some((header, levels)) = tables.list_definition {
            let offset = clx.len() as u32;
            clx.extend_from_slice(header);
            clx.extend_from_slice(levels);
            word[fclcb + 73 * 8..fclcb + 73 * 8 + 4].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 73 * 8 + 4..fclcb + 73 * 8 + 8]
                .copy_from_slice(&(header.len() as u32).to_le_bytes());
        }

        if let Some(overrides) = tables.list_overrides {
            let offset = clx.len() as u32;
            clx.extend_from_slice(overrides);
            word[fclcb + 74 * 8..fclcb + 74 * 8 + 4].copy_from_slice(&offset.to_le_bytes());
            word[fclcb + 74 * 8 + 4..fclcb + 74 * 8 + 8]
                .copy_from_slice(&(overrides.len() as u32).to_le_bytes());
        }

        // fcClx = 0, lcbClx = clx.len() (CLX at start of 1Table).
        word[fclcb + 33 * 8..fclcb + 33 * 8 + 4].copy_from_slice(&0u32.to_le_bytes());
        word[fclcb + 33 * 8 + 4..fclcb + 33 * 8 + 8]
            .copy_from_slice(&(clx.len() as u32).to_le_bytes());

        // --- assemble compound file ---
        let mut comp = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        comp.create_stream("/WordDocument")
            .unwrap()
            .write_all(&word)
            .unwrap();
        comp.create_stream("/1Table")
            .unwrap()
            .write_all(&clx)
            .unwrap();
        if let Some(data) = tables.data {
            comp.create_stream("/Data")
                .unwrap()
                .write_all(data)
                .unwrap();
        }
        comp.flush().unwrap();
        comp.into_inner().into_inner()
    }

    // NilPICFAndBinData containing a checkbox FFData with empty Xstz strings.
    fn checkbox_record(current: u8, default: u16) -> Vec<u8> {
        let mut record = vec![0; 104];
        record[..4].copy_from_slice(&104u32.to_le_bytes());
        record[4..6].copy_from_slice(&68u16.to_le_bytes());
        record[68..72].copy_from_slice(&u32::MAX.to_le_bytes());
        record[72] = 1 | (current << 2);
        record[82..84].copy_from_slice(&default.to_le_bytes());
        record
    }

    fn legacy_checkbox_doc(text: &str, data: &[u8], offsets: &[u32]) -> Document {
        let mut runs = Vec::new();
        let mut offsets = offsets.iter();
        for (cp, unit) in text.encode_utf16().enumerate() {
            if unit == 1 {
                let mut grpprl = vec![0x55, 0x08, 1, 0x06, 0x08, 1, 0x03, 0x6a];
                grpprl.extend_from_slice(&offsets.next().unwrap().to_le_bytes());
                runs.push(SyntheticChpxRun {
                    cp_lim: cp as u32,
                    grpprl: Vec::new(),
                });
                runs.push(SyntheticChpxRun {
                    cp_lim: cp as u32 + 1,
                    grpprl,
                });
            }
        }
        assert!(offsets.next().is_none());
        let bytes = synth_doc_with_ccp_and_tables(
            text,
            "",
            0x00c1,
            0,
            0,
            [text.encode_utf16().count() as u32, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                data: Some(data),
                chpx_runs: (!runs.is_empty()).then_some(&runs),
                ..Default::default()
            },
        );
        Document::open(&bytes).unwrap()
    }

    /// Instruction, visible text, and unresolved reason of each field run.
    fn checkbox_fields(doc: &Document) -> Vec<(String, String, Option<FieldUnsupportedReason>)> {
        doc.model()
            .blocks
            .iter()
            .flat_map(|block| match block {
                Block::Paragraph(p) => p.runs.clone(),
                other => panic!("expected paragraph, got {other:?}"),
            })
            .filter_map(|run| match run.field {
                FieldRole::Simple { instruction } => {
                    Some((instruction, run.text, run.field_unsupported_reason))
                }
                _ => None,
            })
            .collect()
    }

    fn unresolved(fields: &[(String, String, Option<FieldUnsupportedReason>)]) -> usize {
        fields
            .iter()
            .filter(|field| field.2 == Some(FieldUnsupportedReason::NoComputedResult))
            .count()
    }

    #[test]
    fn legacy_checkbox_recovers_current_states_and_keeps_ordinary_characters() {
        let text = concat!(
            "☑☐ ",
            "\x13 FORMCHECKBOX \x01\x14\x15",
            "\x13 FORMCHECKBOX\x01\x15",
            "\x13 formcheckbox \x01\x14stale\x13 PAGE \x143\x15\x15!"
        );
        let mut data = checkbox_record(0, 1);
        let checked = data.len() as u32;
        data.extend(checkbox_record(1, 0));
        let undefined = data.len() as u32;
        data.extend(checkbox_record(25, 1));
        let doc = legacy_checkbox_doc(text, &data, &[checked, 0, undefined]);
        let fields = checkbox_fields(&doc);
        assert_eq!(
            fields.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(),
            ["☒", "☐", "☐"]
        );
        assert!(fields
            .iter()
            .all(|f| f.0.eq_ignore_ascii_case("FORMCHECKBOX") && f.2.is_none()));
        let model = doc.model();
        let Block::Paragraph(p) = &model.blocks[0] else {
            panic!("expected paragraph")
        };
        let visible: String = p.runs.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(visible, "☑☐ ☒☐☐!");
        // The DOCX that WorDF converts to PDF carries the same characters.
        let docx = try_write_docx(&model).unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(docx)).unwrap();
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut xml)
            .unwrap();
        assert!(xml.contains('☒') && !xml.contains("stale"), "{xml}");
    }

    #[test]
    fn legacy_checkbox_in_another_instruction_stays_hidden() {
        let doc = legacy_checkbox_doc(
            "\x13 QUOTE \x13 FORMCHECKBOX \x01\x14\x15\x14cached\x15!",
            &checkbox_record(1, 0),
            &[0],
        );
        let fields = checkbox_fields(&doc);
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].0, "QUOTE");
        assert_eq!(fields[0].1, "cached");
    }

    #[test]
    fn legacy_checkbox_keeps_unrecoverable_fields_even_in_an_empty_paragraph() {
        let mut data = checkbox_record(2, 1); // reserved iRes, plausible default
        let truncated = data.len() as u32;
        data.extend(&checkbox_record(1, 0)[..74]); // declared lcb extends past Data
        let text = concat!(
            "\x13 FORMCHECKBOX \x01\x14\x15\r",
            "\x13 FORMCHECKBOX \x01\x15\r",
            "\x13 FORMCHECKBOX \x14☒\x15\r",
            "\x13 FORMCHECKBOX \x01\x15"
        );
        let doc = legacy_checkbox_doc(text, &data, &[0, truncated, u32::MAX]);
        assert_eq!(doc.model().blocks.len(), 4);
        let fields = checkbox_fields(&doc);
        assert!(fields.iter().all(|field| field.2.is_some()));
        let visible: String = fields.iter().map(|field| field.1.as_str()).collect();
        assert_eq!(visible, "☒");
    }

    #[test]
    fn legacy_checkbox_rejects_mistyped_or_ambiguous_operands() {
        let mut wrong_type = checkbox_record(1, 0);
        wrong_type[72] = 2; // a dropdown FFData
        let mut wrong_header = checkbox_record(1, 0);
        wrong_header[4] = 8;
        let mut wrong_version = checkbox_record(1, 0);
        wrong_version[68] = 0;
        let mut broken_name = checkbox_record(1, 0);
        broken_name[78..80].copy_from_slice(&u16::MAX.to_le_bytes());
        for data in [wrong_type, wrong_header, wrong_version, broken_name] {
            let doc = legacy_checkbox_doc("\x13 FORMCHECKBOX \x01\x14\x15", &data, &[0]);
            assert_eq!(unresolved(&checkbox_fields(&doc)), 1);
        }
        // Two pointers in one instruction cannot identify a unique state.
        let doc = legacy_checkbox_doc(
            "\x13 FORMCHECKBOX \x01\x01\x15",
            &checkbox_record(1, 0),
            &[0, 0],
        );
        assert_eq!(unresolved(&checkbox_fields(&doc)), 1);
    }

    fn append_synthetic_chpx(
        word: &mut Vec<u8>,
        table: &mut Vec<u8>,
        text_fc: usize,
        runs: &[SyntheticChpxRun],
    ) -> (u32, u32) {
        assert!(!runs.is_empty());
        assert!(runs.len() <= 0x65);

        let page_number = word.len().div_ceil(512);
        word.resize(page_number * 512, 0);
        let mut page = [0u8; 512];
        let rgb_base = 4 * (runs.len() + 1);
        let mut chpx_offset = (rgb_base + runs.len() + 1) & !1;

        page[..4].copy_from_slice(&(text_fc as u32).to_le_bytes());
        for (index, run) in runs.iter().enumerate() {
            let fc_lim = (text_fc as u32).saturating_add(run.cp_lim.saturating_mul(2));
            page[4 * (index + 1)..4 * (index + 2)].copy_from_slice(&fc_lim.to_le_bytes());

            if run.grpprl.is_empty() {
                continue;
            }
            assert!(run.grpprl.len() <= u8::MAX as usize);
            assert!(chpx_offset + 1 + run.grpprl.len() < 511);
            page[rgb_base + index] = (chpx_offset / 2) as u8;
            page[chpx_offset] = run.grpprl.len() as u8;
            page[chpx_offset + 1..chpx_offset + 1 + run.grpprl.len()].copy_from_slice(&run.grpprl);
            chpx_offset = (chpx_offset + 1 + run.grpprl.len() + 1) & !1;
        }
        page[511] = runs.len() as u8;
        word.extend_from_slice(&page);

        let offset = table.len() as u32;
        table.extend_from_slice(&(text_fc as u32).to_le_bytes());
        let last_cp = runs.last().expect("non-empty CHPX runs").cp_lim;
        let fc_lim = (text_fc as u32).saturating_add(last_cp.saturating_mul(2));
        table.extend_from_slice(&fc_lim.to_le_bytes());
        table.extend_from_slice(&(page_number as u32).to_le_bytes());
        (offset, 12)
    }

    fn append_synthetic_papx(
        word: &mut Vec<u8>,
        table: &mut Vec<u8>,
        text_fc: usize,
        runs: &[SyntheticPapxRun],
    ) -> (u32, u32) {
        assert!(!runs.is_empty());
        assert!(runs.len() <= u8::MAX as usize);

        let page_number = word.len().div_ceil(512);
        word.resize(page_number * 512, 0);
        let mut page = [0u8; 512];
        let bx_base = 4 * (runs.len() + 1);
        let mut papx_offset = (bx_base + 13 * runs.len() + 1) & !1;

        page[..4].copy_from_slice(&(text_fc as u32).to_le_bytes());
        for (index, run) in runs.iter().enumerate() {
            let fc_lim = (text_fc as u32).saturating_add(run.cp_lim.saturating_mul(2));
            page[4 * (index + 1)..4 * (index + 2)].copy_from_slice(&fc_lim.to_le_bytes());

            let data_len = 2 + run.grpprl.len();
            let encoded_len = if data_len % 2 == 1 {
                page[papx_offset] = data_len.div_ceil(2) as u8;
                page[papx_offset + 1..papx_offset + 3].copy_from_slice(&0u16.to_le_bytes());
                page[papx_offset + 3..papx_offset + 3 + run.grpprl.len()]
                    .copy_from_slice(&run.grpprl);
                1 + data_len
            } else {
                page[papx_offset] = 0;
                page[papx_offset + 1] = (data_len / 2) as u8;
                page[papx_offset + 2..papx_offset + 4].copy_from_slice(&0u16.to_le_bytes());
                page[papx_offset + 4..papx_offset + 4 + run.grpprl.len()]
                    .copy_from_slice(&run.grpprl);
                2 + data_len
            };
            assert!(papx_offset + encoded_len < 511);
            page[bx_base + index * 13] = (papx_offset / 2) as u8;
            papx_offset = (papx_offset + encoded_len + 1) & !1;
        }
        page[511] = runs.len() as u8;
        word.extend_from_slice(&page);

        let offset = table.len() as u32;
        table.extend_from_slice(&(text_fc as u32).to_le_bytes());
        let last_cp = runs.last().expect("non-empty PAPX runs").cp_lim;
        let fc_lim = (text_fc as u32).saturating_add(last_cp.saturating_mul(2));
        table.extend_from_slice(&fc_lim.to_le_bytes());
        table.extend_from_slice(&(page_number as u32).to_le_bytes());
        (offset, 12)
    }

    fn append_plc_with_u16_records(
        clx: &mut Vec<u8>,
        refs: &[u32],
        last_cp: u32,
        lcb_override: Option<u32>,
    ) -> (u32, u32) {
        let offset = clx.len() as u32;
        for cp in refs {
            clx.extend_from_slice(&cp.to_le_bytes());
        }
        clx.extend_from_slice(&last_cp.to_le_bytes());
        for _ in refs {
            clx.extend_from_slice(&0u16.to_le_bytes());
        }
        let actual_lcb = (refs.len() as u32) * 6 + 4;
        (offset, lcb_override.unwrap_or(actual_lcb))
    }

    fn append_plc_with_spa_records(
        clx: &mut Vec<u8>,
        refs: &[u32],
        last_cp: u32,
        lcb_override: Option<u32>,
    ) -> (u32, u32) {
        let offset = clx.len() as u32;
        for cp in refs {
            clx.extend_from_slice(&cp.to_le_bytes());
        }
        clx.extend_from_slice(&last_cp.to_le_bytes());
        for index in 0..refs.len() {
            clx.extend_from_slice(&(index as u32 + 1).to_le_bytes());
            clx.extend_from_slice(&0i32.to_le_bytes());
            clx.extend_from_slice(&0i32.to_le_bytes());
            clx.extend_from_slice(&0i32.to_le_bytes());
            clx.extend_from_slice(&0i32.to_le_bytes());
            clx.extend_from_slice(&0u16.to_le_bytes());
            clx.extend_from_slice(&0u32.to_le_bytes());
        }
        let actual_lcb = (refs.len() as u32) * 30 + 4;
        (offset, lcb_override.unwrap_or(actual_lcb))
    }

    fn append_plcf_sed(
        clx: &mut Vec<u8>,
        cps: &[u32],
        sepx_offsets: Option<&[i32]>,
        lcb_override: Option<u32>,
    ) -> (u32, u32) {
        let offset = clx.len() as u32;
        for cp in cps {
            clx.extend_from_slice(&cp.to_le_bytes());
        }
        let section_count = cps.len().saturating_sub(1);
        if let Some(offsets) = sepx_offsets {
            assert_eq!(offsets.len(), section_count);
        }
        for index in 0..section_count {
            clx.extend_from_slice(&0u16.to_le_bytes());
            clx.extend_from_slice(
                &sepx_offsets
                    .and_then(|offsets| offsets.get(index))
                    .copied()
                    .unwrap_or_default()
                    .to_le_bytes(),
            );
            clx.extend_from_slice(&0u16.to_le_bytes());
            clx.extend_from_slice(&0i32.to_le_bytes());
        }
        let actual_lcb = (cps.len() as u32)
            .saturating_mul(4)
            .saturating_add((cps.len().saturating_sub(1) as u32).saturating_mul(12));
        (offset, lcb_override.unwrap_or(actual_lcb))
    }

    fn section_page_grpprl(
        width_twips: u16,
        height_twips: u16,
        left_twips: u16,
        right_twips: u16,
        top_twips: i16,
        bottom_twips: i16,
        landscape: bool,
    ) -> Vec<u8> {
        let mut grpprl = Vec::new();
        grpprl.extend_from_slice(&0x301Du16.to_le_bytes());
        grpprl.push(if landscape { 2 } else { 1 });
        for (sprm, value) in [
            (0xB01Fu16, width_twips),
            (0xB020, height_twips),
            (0xB021, left_twips),
            (0xB022, right_twips),
        ] {
            grpprl.extend_from_slice(&sprm.to_le_bytes());
            grpprl.extend_from_slice(&value.to_le_bytes());
        }
        for (sprm, value) in [(0x9023u16, top_twips), (0x9024, bottom_twips)] {
            grpprl.extend_from_slice(&sprm.to_le_bytes());
            grpprl.extend_from_slice(&value.to_le_bytes());
        }
        grpprl
    }

    fn push_section_column_count(grpprl: &mut Vec<u8>, columns_minus_one: u16) {
        grpprl.extend_from_slice(&0x500Bu16.to_le_bytes());
        grpprl.extend_from_slice(&columns_minus_one.to_le_bytes());
    }

    fn push_section_evenly_spaced(grpprl: &mut Vec<u8>, evenly_spaced: u8) {
        grpprl.extend_from_slice(&0x3005u16.to_le_bytes());
        grpprl.push(evenly_spaced);
    }

    fn push_section_column_width(grpprl: &mut Vec<u8>, index: u8, width_twips: u16) {
        grpprl.extend_from_slice(&0xF203u16.to_le_bytes());
        grpprl.push(index);
        grpprl.extend_from_slice(&width_twips.to_le_bytes());
    }

    fn push_section_column_custom_spacing(grpprl: &mut Vec<u8>, index: u8, spacing_twips: u16) {
        grpprl.extend_from_slice(&0xF204u16.to_le_bytes());
        grpprl.push(index);
        grpprl.extend_from_slice(&spacing_twips.to_le_bytes());
    }

    fn legacy_doc_with_section_page_grpprls(
        text: &str,
        section_cps: &[u32],
        sepx_grpprls: &[&[u8]],
    ) -> Vec<u8> {
        synth_doc_with_ccp_and_tables(
            text,
            "",
            0x00C1,
            0,
            0,
            [text.encode_utf16().count() as u32, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                plcf_sed_cps: Some(section_cps),
                plcf_sed_sepx_grpprls: Some(sepx_grpprls),
                ..SyntheticDocTables::default()
            },
        )
    }

    fn push_lpx_char_buffer9(out: &mut Vec<u8>, text: &str) {
        let units: Vec<u16> = text.encode_utf16().collect();
        assert!(units.len() <= 9);
        out.extend_from_slice(&(units.len() as u16).to_le_bytes());
        for unit in units.iter().copied() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        for _ in units.len()..9 {
            out.extend_from_slice(&0u16.to_le_bytes());
        }
    }

    fn push_xst(out: &mut Vec<u8>, text: &str) {
        let units: Vec<u16> = text.encode_utf16().collect();
        assert!(units.len() < 56);
        out.extend_from_slice(&(units.len() as u16).to_le_bytes());
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }

    #[test]
    fn legacy_doc_sepx_preserves_section_page_geometry() {
        let section_cps = [0, 5, 10];
        let first = section_page_grpprl(12_240, 15_840, 1_440, 1_800, 720, 900, false);
        let second = section_page_grpprl(15_840, 12_240, 2_160, 1_080, 1_440, 720, true);
        let sepx_grpprls = [first.as_slice(), second.as_slice()];
        let bytes = legacy_doc_with_section_page_grpprls("FIRSTFINAL", &section_cps, &sepx_grpprls);

        let doc = Document::open(&bytes).unwrap();
        let model = doc.model();
        let first_page = model
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::SectionBreak(setup) => Some(setup.page),
                _ => None,
            })
            .expect("SEPX section boundary");

        assert_eq!(first_page.width_pt, 612.0);
        assert_eq!(first_page.height_pt, 792.0);
        assert_eq!(first_page.margin_left_pt, Some(72.0));
        assert_eq!(first_page.margin_right_pt, Some(90.0));
        assert_eq!(first_page.margin_top_pt, Some(36.0));
        assert_eq!(first_page.margin_bottom_pt, Some(45.0));
        assert!(!first_page.landscape);

        let final_page = model.setup.page;
        assert_eq!(final_page.width_pt, 792.0);
        assert_eq!(final_page.height_pt, 612.0);
        assert_eq!(final_page.margin_left_pt, Some(108.0));
        assert_eq!(final_page.margin_right_pt, Some(54.0));
        assert_eq!(final_page.margin_top_pt, Some(72.0));
        assert_eq!(final_page.margin_bottom_pt, Some(36.0));
        assert!(final_page.landscape);
    }

    #[test]
    fn legacy_doc_sepx_preserves_complete_unequal_section_column_counts() {
        let section_cps = [0, 5, 10];
        let mut first = section_page_grpprl(12_240, 15_840, 1_440, 1_440, 1_440, 1_440, false);
        push_section_column_count(&mut first, 1);
        push_section_column_width(&mut first, 0, 2_000);
        push_section_column_custom_spacing(&mut first, 0, 400);
        push_section_column_width(&mut first, 1, 4_000);
        push_section_evenly_spaced(&mut first, 0);

        let mut final_section =
            section_page_grpprl(12_240, 15_840, 1_440, 1_440, 1_440, 1_440, false);
        push_section_column_count(&mut final_section, 2);
        for (index, width) in [(0, 1_500), (1, 2_500), (2, 3_500)] {
            push_section_column_width(&mut final_section, index, width);
        }
        push_section_evenly_spaced(&mut final_section, 0);

        let bytes = legacy_doc_with_section_page_grpprls(
            "FIRSTFINAL",
            &section_cps,
            &[first.as_slice(), final_section.as_slice()],
        );
        let model = Document::open(&bytes).unwrap().model();
        let first_columns = model
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::SectionBreak(setup) => Some(setup.columns),
                _ => None,
            })
            .expect("section boundary");

        assert_eq!(first_columns, Some(2));
        assert_eq!(model.setup.columns, Some(3));
    }

    #[test]
    fn legacy_doc_sepx_preserves_single_section_columns() {
        let section_cps = [0, 4];
        let mut only = section_page_grpprl(11_520, 16_560, 1_200, 1_600, 800, 1_000, false);
        push_section_column_count(&mut only, 2);
        let sepx_grpprls = [only.as_slice()];
        let bytes = legacy_doc_with_section_page_grpprls("ONLY", &section_cps, &sepx_grpprls);

        let model = Document::open(&bytes).unwrap().model();

        assert!(model
            .blocks
            .iter()
            .all(|block| !matches!(block, Block::SectionBreak(_))));
        assert_eq!(model.setup.columns, Some(3));
    }

    #[test]
    fn legacy_doc_malformed_column_sepx_does_not_harm_neighbor() {
        let section_cps = [0, 5, 10];
        let mut malformed = section_page_grpprl(12_240, 15_840, 1_440, 1_440, 1_440, 1_440, false);
        push_section_column_count(&mut malformed, 1);
        malformed.push(0xFF);
        let mut valid = section_page_grpprl(12_240, 15_840, 1_440, 1_440, 1_440, 1_440, false);
        push_section_column_count(&mut valid, 3);
        let sepx_grpprls = [malformed.as_slice(), valid.as_slice()];
        let bytes = legacy_doc_with_section_page_grpprls("FIRSTFINAL", &section_cps, &sepx_grpprls);

        let model = Document::open(&bytes).unwrap().model();
        let first_columns = model
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::SectionBreak(setup) => Some(setup.columns),
                _ => None,
            })
            .expect("section boundary");

        assert_eq!(first_columns, None);
        assert_eq!(model.setup.columns, Some(4));
    }

    #[test]
    fn legacy_doc_sepx_preserves_single_section_page_geometry() {
        let section_cps = [0, 4];
        let only = section_page_grpprl(11_520, 16_560, 1_200, 1_600, 800, 1_000, false);
        let sepx_grpprls = [only.as_slice()];
        let bytes = legacy_doc_with_section_page_grpprls("ONLY", &section_cps, &sepx_grpprls);

        let doc = Document::open(&bytes).unwrap();
        let model = doc.model();

        assert!(model
            .blocks
            .iter()
            .all(|block| !matches!(block, Block::SectionBreak(_))));
        assert_eq!(model.setup.page.width_pt, 576.0);
        assert_eq!(model.setup.page.height_pt, 828.0);
        assert_eq!(model.setup.page.margin_left_pt, Some(60.0));
        assert_eq!(model.setup.page.margin_right_pt, Some(80.0));
        assert_eq!(model.setup.page.margin_top_pt, Some(40.0));
        assert_eq!(model.setup.page.margin_bottom_pt, Some(50.0));
        assert!(!model.setup.page.landscape);
    }

    #[test]
    fn legacy_doc_malformed_sepx_falls_back_per_section() {
        let section_cps = [0, 5, 10];
        let mut malformed = section_page_grpprl(12_240, 15_840, 1_440, 1_800, 720, 900, false);
        malformed.push(0xFF);
        let valid = section_page_grpprl(15_840, 12_240, 2_160, 1_080, 1_440, 720, true);
        let sepx_grpprls = [malformed.as_slice(), valid.as_slice()];
        let bytes = legacy_doc_with_section_page_grpprls("FIRSTFINAL", &section_cps, &sepx_grpprls);

        let doc = Document::open(&bytes).unwrap();
        let model = doc.model();
        let first_page = model
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::SectionBreak(setup) => Some(setup.page),
                _ => None,
            })
            .expect("outer PlcfSed remains valid");

        assert_eq!(first_page.width_pt, 612.0);
        assert_eq!(first_page.height_pt, 792.0);
        assert_eq!(first_page.margin_left_pt, None);
        assert_eq!(first_page.margin_right_pt, None);
        assert_eq!(first_page.margin_top_pt, None);
        assert_eq!(first_page.margin_bottom_pt, None);
        assert!(!first_page.landscape);
        assert_eq!(model.setup.page.width_pt, 792.0);
        assert_eq!(model.setup.page.height_pt, 612.0);
        assert!(model.setup.page.landscape);
    }

    #[test]
    fn legacy_doc_sepx_partial_geometry_uses_word_defaults() {
        let section_cps = [0, 4];
        let mut partial = Vec::new();
        partial.extend_from_slice(&0xB021u16.to_le_bytes());
        partial.extend_from_slice(&1_440u16.to_le_bytes());
        let sepx_grpprls = [partial.as_slice()];
        let bytes = legacy_doc_with_section_page_grpprls("ONLY", &section_cps, &sepx_grpprls);

        let doc = Document::open(&bytes).unwrap();
        let page = doc.model().setup.page;

        assert_eq!(page.width_pt, 612.0);
        assert_eq!(page.height_pt, 792.0);
        assert_eq!(page.margin_left_pt, Some(72.0));
        assert!(!page.landscape);
    }

    #[test]
    fn legacy_doc_plcfsed_clamps_final_cp_beyond_main_story() {
        let section_cps = [0, 5, 12];
        let first = section_page_grpprl(12_240, 15_840, 1_440, 1_800, 720, 900, false);
        let second = section_page_grpprl(15_840, 12_240, 2_160, 1_080, 1_440, 720, true);
        let sepx_grpprls = [first.as_slice(), second.as_slice()];
        let bytes = legacy_doc_with_section_page_grpprls("FIRSTFINAL", &section_cps, &sepx_grpprls);

        let doc = Document::open(&bytes).unwrap();
        let model = doc.model();

        assert_eq!(
            model
                .blocks
                .iter()
                .filter(|block| matches!(block, Block::SectionBreak(_)))
                .count(),
            1
        );
        assert_eq!(model.setup.page.width_pt, 792.0);
        assert_eq!(model.setup.page.height_pt, 612.0);
        assert!(model.setup.page.landscape);
    }

    #[test]
    fn refuses_encrypted_document() {
        // fEncrypted = bit 8 (0x0100); fObfuscated = bit 15 (0x8000).
        let bytes = synth_doc_ex("x", "y", 0x00C1, 0, 0x0100 | 0x8000);
        assert!(matches!(
            Document::open(&bytes),
            Err(Error::Encrypted { obfuscated: true })
        ));
    }

    #[test]
    fn refuses_pre_word97_version() {
        // nFib 0x0065 = Word 6.0 (< 0x00C1).
        let bytes = synth_doc_ex("x", "y", 0x0065, 0, 0);
        assert!(matches!(
            Document::open(&bytes),
            Err(Error::UnsupportedVersion(0x0065))
        ));
    }

    #[test]
    fn lid_selects_korean_codepage() {
        // Korean lid 0x0412 -> cp949 -> EUC_KR; default lid -> cp1252.
        let kr = synth_doc_ex("본문", "", 0x00C1, 0x0412, 0);
        let doc = Document::open(&kr).unwrap();
        // The codepage surfaces on the model metadata (fib is now backend-private).
        assert_eq!(doc.model().meta.codepage, 949);
        assert!(std::ptr::eq(
            text::encoding_for_codepage(949),
            encoding_rs::EUC_KR
        ));
        assert!(std::ptr::eq(
            text::encoding_for_codepage(0),
            encoding_rs::WINDOWS_1252
        ));
    }

    #[test]
    fn opened_legacy_doc_uses_lfolvl_start_override() {
        let text = "alpha\rbeta\r";
        let text_end = text.encode_utf16().count() as u32;
        let runs = [SyntheticPapxRun {
            cp_lim: text_end,
            grpprl: vec![
                0x0A, 0x26, 0x00, // sprmPIlvl = 0
                0x0B, 0x46, 0x01, 0x00, // sprmPIlfo = 1
            ],
        }];

        let mut list_header = Vec::new();
        list_header.extend_from_slice(&1i16.to_le_bytes());
        let mut lstf = [0u8; 28];
        lstf[0..4].copy_from_slice(&42i32.to_le_bytes());
        lstf[26] = 0x01;
        list_header.extend_from_slice(&lstf);

        let mut list_level = vec![0u8; 28];
        list_level[0..4].copy_from_slice(&1i32.to_le_bytes());
        list_level[6] = 1;
        list_level[15] = 1;
        list_level.extend_from_slice(&2u16.to_le_bytes());
        list_level.extend_from_slice(&0u16.to_le_bytes());
        list_level.extend_from_slice(&('.' as u16).to_le_bytes());

        let mut list_overrides = Vec::new();
        list_overrides.extend_from_slice(&1u32.to_le_bytes());
        let mut lfo = [0u8; 16];
        lfo[0..4].copy_from_slice(&42i32.to_le_bytes());
        lfo[12] = 1;
        list_overrides.extend_from_slice(&lfo);
        list_overrides.extend_from_slice(&0u32.to_le_bytes());
        list_overrides.extend_from_slice(&5i32.to_le_bytes());
        list_overrides.extend_from_slice(&(1u32 << 4).to_le_bytes());

        let bytes = synth_doc_with_ccp_and_tables(
            text,
            "",
            0x00C1,
            0,
            0,
            [text_end, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                papx_runs: Some(&runs),
                list_definition: Some((&list_header, &list_level)),
                list_overrides: Some(&list_overrides),
                ..SyntheticDocTables::default()
            },
        );
        let document = Document::open(&bytes).expect("synthetic legacy list document opens");

        assert_eq!(document.text(), "5. alpha\n6. beta");
        let model = document.model();
        let labels: Vec<_> = model
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(paragraph) => paragraph
                    .props
                    .list
                    .as_ref()
                    .map(|list| list.label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["5. ", "6. "]);
    }

    #[test]
    fn missing_word_document_stream_errors() {
        let mut comp = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        comp.create_stream("/1Table")
            .unwrap()
            .write_all(b"x")
            .unwrap();
        comp.flush().unwrap();
        let bytes = comp.into_inner().into_inner();
        assert!(matches!(
            Document::open(&bytes),
            Err(Error::MissingStream("WordDocument"))
        ));
    }

    #[test]
    fn docx_input_is_not_legacy_word() {
        assert!(matches!(
            Document::open(b"PK\x03\x04garbage"),
            Err(Error::NotOle2)
        ));
    }

    fn prm0(isprm: u8, value: u8) -> u16 {
        (u16::from(value) << 8) | (u16::from(isprm) << 1)
    }

    fn prm1(index: u16) -> u16 {
        assert!(index <= 0x7FFF);
        (index << 1) | 1
    }

    fn legacy_pcd_prm0_doc(
        text_utf16: &str,
        ansi_tail: &str,
        piece_prms: [u16; 2],
        chpx_runs: Option<&[SyntheticChpxRun]>,
    ) -> Vec<u8> {
        let ccp_text = text_utf16
            .encode_utf16()
            .count()
            .saturating_add(ansi_tail.len()) as u32;
        synth_doc_with_ccp_and_tables(
            text_utf16,
            ansi_tail,
            0x00C1,
            0,
            0,
            [ccp_text, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                piece_prms,
                chpx_runs,
                ..SyntheticDocTables::default()
            },
        )
    }

    fn legacy_pcd_prm1_doc(
        text_utf16: &str,
        ansi_tail: &str,
        piece_prms: [u16; 2],
        prcs: &[&[u8]],
        chpx_runs: Option<&[SyntheticChpxRun]>,
    ) -> Vec<u8> {
        let ccp_text = text_utf16
            .encode_utf16()
            .count()
            .saturating_add(ansi_tail.len()) as u32;
        synth_doc_with_ccp_and_tables(
            text_utf16,
            ansi_tail,
            0x00C1,
            0,
            0,
            [ccp_text, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                prcs: Some(prcs),
                piece_prms,
                chpx_runs,
                ..SyntheticDocTables::default()
            },
        )
    }

    fn paragraph_run_toggles(model: &DocModel) -> Vec<(&str, [bool; 6])> {
        let Block::Paragraph(paragraph) = &model.blocks[0] else {
            panic!("synthetic legacy block must be a paragraph");
        };
        paragraph
            .runs
            .iter()
            .map(|run| {
                (
                    run.text.as_str(),
                    [
                        run.props.bold,
                        run.props.italic,
                        run.props.strike,
                        run.props.small_caps,
                        run.props.caps,
                        run.props.hidden,
                    ],
                )
            })
            .collect()
    }

    #[test]
    fn opened_legacy_doc_applies_literal_pcd_prm0_character_toggles() {
        for (isprm, expected) in [
            (0x55, [true, false, false, false, false, false]),
            (0x56, [false, true, false, false, false, false]),
            (0x57, [false, false, true, false, false, false]),
            (0x5A, [false, false, false, true, false, false]),
            (0x5B, [false, false, false, false, true, false]),
            (0x5C, [false, false, false, false, false, true]),
        ] {
            let bytes = legacy_pcd_prm0_doc("X\r", "", [prm0(isprm, 1), 0], None);
            let document = Document::open(&bytes).unwrap();
            let model = document.model();

            assert_eq!(
                paragraph_run_toggles(&model),
                vec![("X", expected)],
                "literal Prm0 isprm 0x{isprm:02X} was not applied"
            );
        }
    }

    #[test]
    fn legacy_doc_pcd_prm1_stays_aligned_across_piece_encodings_and_surrogates() {
        let bold = [0x35, 0x08, 1];
        let italic = [0x36, 0x08, 1];
        let prcs = [&bold[..], &italic[..]];
        let bytes = legacy_pcd_prm1_doc("A\u{1F600}", "Tail\r", [prm1(0), prm1(1)], &prcs, None);
        let document = Document::open(&bytes).unwrap();

        assert_eq!(document.text(), "A\u{1F600}Tail");
        assert_eq!(
            paragraph_run_toggles(&document.model()),
            vec![
                ("A\u{1F600}", [true, false, false, false, false, false]),
                ("Tail", [false, true, false, false, false, false]),
            ]
        );
    }

    #[test]
    fn legacy_doc_pcd_prm1_overrides_chpx_and_preserves_unmodified_properties() {
        let chpx = [SyntheticChpxRun {
            cp_lim: 4,
            grpprl: vec![
                0x35, 0x08, 1, // bold
                0x0C, 0x2A, 7, // yellow highlight
            ],
        }];
        let overlay = [
            0x35, 0x08, 0, // bold off
            0x36, 0x08, 1, // italic on
        ];
        let prcs = [&overlay[..]];
        let bytes = legacy_pcd_prm1_doc("Mix\r", "", [prm1(0), 0], &prcs, Some(&chpx));
        let model = Document::open(&bytes).unwrap().model();

        assert_eq!(
            paragraph_run_toggles(&model),
            vec![("Mix", [false, true, false, false, false, false])]
        );
        let Block::Paragraph(paragraph) = &model.blocks[0] else {
            panic!("synthetic legacy block must be a paragraph");
        };
        assert_eq!(paragraph.runs[0].props.highlight.as_deref(), Some("yellow"));
    }

    #[test]
    fn missing_or_style_dependent_pcd_prm1_keeps_chpx_formatting() {
        let bold_chpx = [SyntheticChpxRun {
            cp_lim: 4,
            grpprl: vec![0x35, 0x08, 1],
        }];
        let style_relative = [0x35, 0x08, 0x80];
        let prcs = [&style_relative[..]];
        for raw_prm in [prm1(0), prm1(1)] {
            let bytes = legacy_pcd_prm1_doc("Keep\r", "", [raw_prm, 0], &prcs, Some(&bold_chpx));
            assert_eq!(
                paragraph_run_toggles(&Document::open(&bytes).unwrap().model()),
                vec![("Keep", [true, false, false, false, false, false])]
            );
        }
    }

    #[test]
    fn equal_effective_pcd_prm1_properties_coalesce_across_piece_boundaries() {
        let bold_a = [0x35, 0x08, 1];
        let bold_b = [0x35, 0x08, 1];
        let prcs = [&bold_a[..], &bold_b[..]];
        let bytes = legacy_pcd_prm1_doc("A\u{1F600}", "Tail\r", [prm1(0), prm1(1)], &prcs, None);

        assert_eq!(
            paragraph_run_toggles(&Document::open(&bytes).unwrap().model()),
            vec![("A\u{1F600}Tail", [true, false, false, false, false, false])]
        );
    }

    #[test]
    fn legacy_doc_pcd_prm0_stays_aligned_across_piece_encodings_and_surrogates() {
        let bytes =
            legacy_pcd_prm0_doc("A\u{1F600}", "Tail\r", [prm0(0x55, 1), prm0(0x56, 1)], None);
        let document = Document::open(&bytes).unwrap();
        assert_eq!(document.text(), "A\u{1F600}Tail");

        assert_eq!(
            paragraph_run_toggles(&document.model()),
            vec![
                ("A\u{1F600}", [true, false, false, false, false, false]),
                ("Tail", [false, true, false, false, false, false]),
            ]
        );
    }

    #[test]
    fn legacy_doc_pcd_prm0_overrides_chpx_but_preserves_other_properties() {
        let bold = [SyntheticChpxRun {
            cp_lim: 4,
            grpprl: vec![0x35, 0x08, 1],
        }];

        let explicit_off = legacy_pcd_prm0_doc("Off\r", "", [prm0(0x55, 0), 0], Some(&bold));
        assert_eq!(
            paragraph_run_toggles(&Document::open(&explicit_off).unwrap().model()),
            vec![("Off", [false; 6])]
        );

        let additive = legacy_pcd_prm0_doc("Add\r", "", [prm0(0x56, 1), 0], Some(&bold));
        assert_eq!(
            paragraph_run_toggles(&Document::open(&additive).unwrap().model()),
            vec![("Add", [true, true, false, false, false, false])]
        );
    }

    #[test]
    fn unsupported_pcd_prm_values_leave_chpx_formatting_unchanged() {
        let bold = [SyntheticChpxRun {
            cp_lim: 5,
            grpprl: vec![0x35, 0x08, 1],
        }];
        for raw_prm in [
            0,
            1,
            prm0(0x54, 1),
            prm0(0x55, 0x80),
            prm0(0x55, 0x81),
            prm0(0x55, 2),
        ] {
            let bytes = legacy_pcd_prm0_doc("Keep\r", "", [raw_prm, 0], Some(&bold));
            assert_eq!(
                paragraph_run_toggles(&Document::open(&bytes).unwrap().model()),
                vec![("Keep", [true, false, false, false, false, false])],
                "unsupported raw PRM 0x{raw_prm:04X} changed CHPX formatting"
            );
        }
    }

    #[test]
    fn equal_effective_pcd_prm0_properties_coalesce_across_piece_boundaries() {
        let bytes =
            legacy_pcd_prm0_doc("A\u{1F600}", "Tail\r", [prm0(0x55, 1), prm0(0x55, 1)], None);
        assert_eq!(
            paragraph_run_toggles(&Document::open(&bytes).unwrap().model()),
            vec![("A\u{1F600}Tail", [true, false, false, false, false, false])]
        );
    }

    fn legacy_chpx_highlight_doc() -> Vec<u8> {
        let text = "YellowPlainDark";
        let runs = [
            SyntheticChpxRun {
                cp_lim: 6,
                grpprl: vec![0x0C, 0x2A, 7],
            },
            SyntheticChpxRun {
                cp_lim: 11,
                grpprl: vec![0x0C, 0x2A, 0],
            },
            SyntheticChpxRun {
                cp_lim: 15,
                grpprl: vec![0x0C, 0x2A, 14],
            },
        ];
        synth_doc_with_ccp_and_tables(
            text,
            "",
            0x00C1,
            0,
            0,
            [text.encode_utf16().count() as u32, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                chpx_runs: Some(&runs),
                ..SyntheticDocTables::default()
            },
        )
    }
    fn paragraph_run_highlights(model: &DocModel) -> Vec<(&str, Option<&str>)> {
        let Block::Paragraph(paragraph) = &model.blocks[0] else {
            panic!("synthetic legacy block must be a paragraph");
        };
        paragraph
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.props.highlight.as_deref()))
            .collect()
    }

    #[test]
    fn opened_legacy_doc_preserves_chpx_text_highlighting() {
        let document = Document::open(&legacy_chpx_highlight_doc()).unwrap();
        let model = document.model();

        assert_eq!(
            paragraph_run_highlights(&model),
            vec![
                ("Yellow", Some("yellow")),
                ("Plain", None),
                ("Dark", Some("darkYellow")),
            ]
        );
    }

    fn legacy_chpx_capitalization_doc() -> Vec<u8> {
        let text = "SmallPlainCapsBoth";
        let runs = [
            SyntheticChpxRun {
                cp_lim: 5,
                grpprl: vec![0x3A, 0x08, 1],
            },
            SyntheticChpxRun {
                cp_lim: 10,
                grpprl: vec![0x3A, 0x08, 0, 0x3B, 0x08, 0],
            },
            SyntheticChpxRun {
                cp_lim: 14,
                grpprl: vec![0x3B, 0x08, 1],
            },
            SyntheticChpxRun {
                cp_lim: 18,
                grpprl: vec![0x3A, 0x08, 1, 0x3B, 0x08, 1],
            },
        ];
        synth_doc_with_ccp_and_tables(
            text,
            "",
            0x00C1,
            0,
            0,
            [text.encode_utf16().count() as u32, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                chpx_runs: Some(&runs),
                ..SyntheticDocTables::default()
            },
        )
    }

    fn paragraph_run_capitalization(model: &DocModel) -> Vec<(&str, bool, bool)> {
        let Block::Paragraph(paragraph) = &model.blocks[0] else {
            panic!("synthetic legacy block must be a paragraph");
        };
        paragraph
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.props.small_caps, run.props.caps))
            .collect()
    }

    #[test]
    fn opened_legacy_doc_preserves_chpx_capitalization() {
        let document = Document::open(&legacy_chpx_capitalization_doc()).unwrap();
        let model = document.model();

        assert_eq!(
            paragraph_run_capitalization(&model),
            vec![
                ("Small", true, false),
                ("Plain", false, false),
                ("Caps", false, true),
                ("Both", true, true),
            ]
        );
    }

    fn legacy_chpx_run_rtl_doc() -> Vec<u8> {
        let text = "RtlPlainRtl";
        let runs = [
            SyntheticChpxRun {
                cp_lim: 3,
                grpprl: vec![0x5A, 0x08, 1],
            },
            SyntheticChpxRun {
                cp_lim: 8,
                grpprl: vec![0x5A, 0x08, 0],
            },
            SyntheticChpxRun {
                cp_lim: 11,
                grpprl: vec![0x5A, 0x08, 1],
            },
        ];
        synth_doc_with_ccp_and_tables(
            text,
            "",
            0x00C1,
            0,
            0,
            [text.encode_utf16().count() as u32, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                chpx_runs: Some(&runs),
                ..SyntheticDocTables::default()
            },
        )
    }

    fn paragraph_run_directions(model: &DocModel) -> Vec<(&str, bool)> {
        let Block::Paragraph(paragraph) = &model.blocks[0] else {
            panic!("synthetic legacy block must be a paragraph");
        };
        paragraph
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.props.rtl))
            .collect()
    }

    #[test]
    fn opened_legacy_doc_preserves_chpx_run_rtl() {
        let document = Document::open(&legacy_chpx_run_rtl_doc()).unwrap();

        assert_eq!(
            paragraph_run_directions(&document.model()),
            vec![("Rtl", true), ("Plain", false), ("Rtl", true)]
        );
    }

    fn legacy_paragraph_indent_doc() -> Vec<u8> {
        let paragraphs = [
            (
                "LtrFirst",
                false,
                [(0x845Eu16, 720i16), (0x845D, 1440), (0x465F, 120)],
                240i16,
                false,
                false,
            ),
            (
                "RtlFirst",
                true,
                [(0x845E, 720), (0x845D, 1440), (0x465F, 120)],
                240,
                false,
                false,
            ),
            (
                "RtlHanging",
                true,
                [(0x845E, 720), (0x845D, 360), (0x465F, 0)],
                -360,
                false,
                false,
            ),
            (
                "LastValid",
                false,
                [(0x845E, 400), (0x845E, 32000), (0x465F, 0)],
                0,
                true,
                false,
            ),
            (
                "RtlLate",
                true,
                [(0x845E, 720), (0x845D, 1440), (0x465F, 120)],
                240,
                false,
                true,
            ),
        ];
        let mut text = String::new();
        let mut runs = Vec::new();
        for (label, bidi, indents, first_line, truncate_suffix, bidi_after) in paragraphs {
            text.push_str(label);
            text.push('\r');
            let mut grpprl = Vec::new();
            if !bidi_after {
                grpprl.extend_from_slice(&[0x41, 0x24, u8::from(bidi)]);
            }
            for (sprm, value) in indents {
                grpprl.extend_from_slice(&sprm.to_le_bytes());
                grpprl.extend_from_slice(&value.to_le_bytes());
            }
            grpprl.extend_from_slice(&0x8460u16.to_le_bytes());
            grpprl.extend_from_slice(&first_line.to_le_bytes());
            if truncate_suffix {
                grpprl.extend_from_slice(&0x845Du16.to_le_bytes());
            }
            if bidi_after {
                grpprl.extend_from_slice(&[0x41, 0x24, u8::from(bidi)]);
            }
            runs.push(SyntheticPapxRun {
                cp_lim: text.encode_utf16().count() as u32,
                grpprl,
            });
        }
        for (label, grpprl) in [
            (
                "StyleRtl",
                vec![
                    0x00, 0x46, 0x01, 0x00, // paragraph style 1 supplies RTL
                    0x5E, 0x84, 0xE8, 0x03, // direct logical left = 1000
                    0x5D, 0x84, 0x58, 0x02, // direct logical right = 600
                    0x5F, 0x46, 0x78, 0x00, // direct nest = 120
                    0x60, 0x84, 0xF0, 0x00, // direct first line = 240
                ],
            ),
            (
                "StyleNestOnly",
                vec![
                    0x00, 0x46, 0x01, 0x00, // style supplies direction and indent base
                    0x5F, 0x46, 0x78, 0x00, // nest without a direct left base
                ],
            ),
            (
                "StyleOnly",
                vec![
                    0x00, 0x46, 0x01, 0x00, // style supplies all paragraph properties
                ],
            ),
            (
                "StyleDirectLtr",
                vec![
                    0x00, 0x46, 0x01, 0x00, // style supplies RTL indents
                    0x41, 0x24, 0x00, // final direct direction is LTR
                ],
            ),
        ] {
            text.push_str(label);
            text.push('\r');
            runs.push(SyntheticPapxRun {
                cp_lim: text.encode_utf16().count() as u32,
                grpprl,
            });
        }
        let text_end = text.encode_utf16().count() as u32;
        let stylesheet = synthetic_paragraph_stylesheet_grpprl(&[
            0x41, 0x24, 0x01, // style RTL
            0x5E, 0x84, 0xD0, 0x02, // style logical left = 720
            0x5D, 0x84, 0xA0, 0x05, // style logical right = 1440
            0x60, 0x84, 0x98, 0xFE, // style hanging indent = -360
        ]);
        synth_doc_with_ccp_and_tables(
            &text,
            "",
            0x00C1,
            0,
            0,
            [text_end, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                stylesheet: Some(&stylesheet),
                papx_runs: Some(&runs),
                ..SyntheticDocTables::default()
            },
        )
    }

    type ParagraphIndentSignature = (
        String,
        bool,
        Option<f32>,
        Option<f32>,
        Option<f32>,
        Option<f32>,
    );

    fn paragraph_indent_signature(model: &DocModel) -> Vec<ParagraphIndentSignature> {
        model
            .blocks
            .iter()
            .map(|block| {
                let Block::Paragraph(paragraph) = block else {
                    panic!("synthetic legacy block must be a paragraph");
                };
                (
                    paragraph.text(),
                    paragraph.props.bidi,
                    paragraph.props.indent.left_pt,
                    paragraph.props.indent.right_pt,
                    paragraph.props.indent.first_line_pt,
                    paragraph.props.indent.hanging_pt,
                )
            })
            .collect()
    }

    fn expected_legacy_paragraph_indent_signature() -> Vec<ParagraphIndentSignature> {
        vec![
            (
                "LtrFirst".to_string(),
                false,
                Some(42.0),
                Some(72.0),
                Some(12.0),
                None,
            ),
            (
                "RtlFirst".to_string(),
                true,
                Some(72.0),
                Some(42.0),
                Some(12.0),
                None,
            ),
            (
                "RtlHanging".to_string(),
                true,
                Some(18.0),
                Some(36.0),
                None,
                Some(18.0),
            ),
            ("LastValid".to_string(), false, Some(20.0), None, None, None),
            (
                "RtlLate".to_string(),
                true,
                Some(72.0),
                Some(42.0),
                Some(12.0),
                None,
            ),
            (
                "StyleRtl".to_string(),
                true,
                Some(30.0),
                Some(56.0),
                Some(12.0),
                None,
            ),
            (
                "StyleNestOnly".to_string(),
                true,
                Some(72.0),
                Some(42.0),
                None,
                Some(18.0),
            ),
            (
                "StyleOnly".to_string(),
                true,
                Some(72.0),
                Some(36.0),
                None,
                Some(18.0),
            ),
            (
                "StyleDirectLtr".to_string(),
                false,
                Some(36.0),
                Some(72.0),
                None,
                Some(18.0),
            ),
        ]
    }

    #[test]
    fn opened_legacy_doc_preserves_modern_logical_paragraph_indents() {
        let document = Document::open(&legacy_paragraph_indent_doc()).unwrap();

        assert_eq!(
            paragraph_indent_signature(&document.model()),
            expected_legacy_paragraph_indent_signature()
        );
    }

    fn push_paragraph_spacing_twips(grpprl: &mut Vec<u8>, sprm: u16, value: u16) {
        grpprl.extend_from_slice(&sprm.to_le_bytes());
        grpprl.extend_from_slice(&value.to_le_bytes());
    }

    fn push_paragraph_line_spacing(grpprl: &mut Vec<u8>, dya_line: u16, multiple: u16) {
        grpprl.extend_from_slice(&0x6412u16.to_le_bytes());
        grpprl.extend_from_slice(&dya_line.to_le_bytes());
        grpprl.extend_from_slice(&multiple.to_le_bytes());
    }

    fn legacy_paragraph_spacing_doc() -> Vec<u8> {
        const SPRM_P_DYA_BEFORE: u16 = 0xA413;
        const SPRM_P_DYA_AFTER: u16 = 0xA414;

        let mut style_grpprl = Vec::new();
        push_paragraph_spacing_twips(&mut style_grpprl, SPRM_P_DYA_BEFORE, 360);
        push_paragraph_spacing_twips(&mut style_grpprl, SPRM_P_DYA_AFTER, 180);
        push_paragraph_line_spacing(&mut style_grpprl, 360, 1);
        let stylesheet = synthetic_paragraph_stylesheet_grpprl(&style_grpprl);

        let mut paragraphs = Vec::new();
        paragraphs.push(("Default", Vec::new()));

        let mut direct = Vec::new();
        push_paragraph_spacing_twips(&mut direct, SPRM_P_DYA_BEFORE, 240);
        push_paragraph_spacing_twips(&mut direct, SPRM_P_DYA_AFTER, 120);
        push_paragraph_line_spacing(&mut direct, 360, 1);
        paragraphs.push(("Direct", direct));

        let mut last_valid = Vec::new();
        push_paragraph_spacing_twips(&mut last_valid, SPRM_P_DYA_BEFORE, 200);
        push_paragraph_spacing_twips(&mut last_valid, SPRM_P_DYA_BEFORE, 32_000);
        push_paragraph_spacing_twips(&mut last_valid, SPRM_P_DYA_AFTER, 100);
        push_paragraph_spacing_twips(&mut last_valid, SPRM_P_DYA_AFTER, 32_000);
        push_paragraph_line_spacing(&mut last_valid, 480, 1);
        push_paragraph_line_spacing(&mut last_valid, 32_000, 1);
        paragraphs.push(("LastValid", last_valid));

        let mut at_least = Vec::new();
        push_paragraph_line_spacing(&mut at_least, 240, 0);
        paragraphs.push(("AtLeast", at_least));

        paragraphs.push(("StyleOnly", vec![0x00, 0x46, 0x01, 0x00]));

        let mut style_direct = vec![0x00, 0x46, 0x01, 0x00];
        push_paragraph_spacing_twips(&mut style_direct, SPRM_P_DYA_AFTER, 0);
        push_paragraph_line_spacing(&mut style_direct, 480, 1);
        paragraphs.push(("StyleDirect", style_direct));

        let mut style_at_least = vec![0x00, 0x46, 0x01, 0x00];
        push_paragraph_line_spacing(&mut style_at_least, 240, 0);
        paragraphs.push(("StyleAtLeast", style_at_least));

        let mut style_exact = vec![0x00, 0x46, 0x01, 0x00];
        push_paragraph_line_spacing(&mut style_exact, 0xFF10, 0);
        paragraphs.push(("StyleExact", style_exact));

        let mut style_zero_line = vec![0x00, 0x46, 0x01, 0x00];
        push_paragraph_line_spacing(&mut style_zero_line, 0, 1);
        paragraphs.push(("StyleZeroLine", style_zero_line));

        let mut style_invalid_line = vec![0x00, 0x46, 0x01, 0x00];
        push_paragraph_line_spacing(&mut style_invalid_line, 480, 2);
        paragraphs.push(("StyleInvalidLine", style_invalid_line));

        let mut style_reset = Vec::new();
        push_paragraph_spacing_twips(&mut style_reset, SPRM_P_DYA_BEFORE, 240);
        push_paragraph_line_spacing(&mut style_reset, 480, 1);
        style_reset.extend_from_slice(&[0x00, 0x46, 0x01, 0x00]);
        push_paragraph_spacing_twips(&mut style_reset, SPRM_P_DYA_AFTER, 60);
        paragraphs.push(("StyleReset", style_reset));

        let mut valid_prefix = Vec::new();
        push_paragraph_spacing_twips(&mut valid_prefix, SPRM_P_DYA_BEFORE, 300);
        valid_prefix.extend_from_slice(&SPRM_P_DYA_AFTER.to_le_bytes());
        paragraphs.push(("ValidPrefix", valid_prefix));

        let mut text = String::new();
        let mut runs = Vec::new();
        for (label, grpprl) in paragraphs {
            text.push_str(label);
            text.push('\r');
            runs.push(SyntheticPapxRun {
                cp_lim: text.encode_utf16().count() as u32,
                grpprl,
            });
        }
        let text_end = text.encode_utf16().count() as u32;
        synth_doc_with_ccp_and_tables(
            &text,
            "",
            0x00C1,
            0,
            0,
            [text_end, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                stylesheet: Some(&stylesheet),
                papx_runs: Some(&runs),
                ..SyntheticDocTables::default()
            },
        )
    }

    type ParagraphSpacingSignature = (String, Option<f32>, Option<f32>, Option<f32>);

    fn paragraph_spacing_signature(model: &DocModel) -> Vec<ParagraphSpacingSignature> {
        model
            .blocks
            .iter()
            .map(|block| {
                let Block::Paragraph(paragraph) = block else {
                    panic!("synthetic legacy block must be a paragraph");
                };
                (
                    paragraph.text(),
                    paragraph.props.spacing.before_pt,
                    paragraph.props.spacing.after_pt,
                    paragraph.props.spacing.line_pct,
                )
            })
            .collect()
    }

    fn expected_legacy_paragraph_spacing_signature() -> Vec<ParagraphSpacingSignature> {
        vec![
            ("Default".to_string(), Some(0.0), Some(0.0), Some(1.0)),
            ("Direct".to_string(), Some(12.0), Some(6.0), Some(1.5)),
            ("LastValid".to_string(), Some(10.0), Some(5.0), Some(2.0)),
            ("AtLeast".to_string(), Some(0.0), Some(0.0), None),
            ("StyleOnly".to_string(), Some(18.0), Some(9.0), Some(1.5)),
            ("StyleDirect".to_string(), Some(18.0), Some(0.0), Some(2.0)),
            ("StyleAtLeast".to_string(), Some(18.0), Some(9.0), None),
            ("StyleExact".to_string(), Some(18.0), Some(9.0), None),
            ("StyleZeroLine".to_string(), Some(18.0), Some(9.0), None),
            (
                "StyleInvalidLine".to_string(),
                Some(18.0),
                Some(9.0),
                Some(1.5),
            ),
            ("StyleReset".to_string(), Some(18.0), Some(3.0), Some(1.5)),
            ("ValidPrefix".to_string(), Some(15.0), Some(0.0), Some(1.0)),
        ]
    }

    #[test]
    fn opened_legacy_doc_preserves_bounded_paragraph_spacing() {
        let document = Document::open(&legacy_paragraph_spacing_doc()).unwrap();

        assert_eq!(
            paragraph_spacing_signature(&document.model()),
            expected_legacy_paragraph_spacing_signature()
        );
    }

    #[test]
    fn opened_legacy_doc_preserves_tdef_table_column_proportions() {
        let text = "left\u{7}right\u{7}\u{7}";
        let first_cell_end = "left\u{7}".encode_utf16().count() as u32;
        let second_cell_end = "left\u{7}right\u{7}".encode_utf16().count() as u32;
        let row_end = text.encode_utf16().count() as u32;
        let mut row_grpprl = vec![
            0x16, 0x24, 0x01, // sprmPFInTable
            0x17, 0x24, 0x01, // sprmPFTtp
            0x08, 0xD6, 0x30, 0x00, // sprmTDefTable, cb=48
            0x02, // two cells
        ];
        for boundary in [-500i16, 500, 3500] {
            row_grpprl.extend_from_slice(&boundary.to_le_bytes());
        }
        row_grpprl.extend_from_slice(&[0u8; 40]); // two TC80 records
        let runs = [
            SyntheticPapxRun {
                cp_lim: first_cell_end,
                grpprl: vec![0x16, 0x24, 0x01],
            },
            SyntheticPapxRun {
                cp_lim: second_cell_end,
                grpprl: vec![0x16, 0x24, 0x01],
            },
            SyntheticPapxRun {
                cp_lim: row_end,
                grpprl: row_grpprl,
            },
        ];
        let bytes = synth_doc_with_ccp_and_tables(
            text,
            "",
            0x00C1,
            0,
            0,
            [row_end, 0, 0, 0, 0, 0],
            SyntheticDocTables {
                papx_runs: Some(&runs),
                ..SyntheticDocTables::default()
            },
        );

        let document = Document::open(&bytes).unwrap();
        let model = document.model();
        let Block::Table(table) = &model.blocks[0] else {
            panic!("synthetic legacy block must be a table");
        };
        assert_eq!(table.rows[0].cells.len(), 2);
        assert_eq!(table.col_widths_pct.len(), 2);
        assert!((table.col_widths_pct[0] - 0.25).abs() < f32::EPSILON);
        assert!((table.col_widths_pct[1] - 0.75).abs() < f32::EPSILON);
    }

    #[test]
    fn legacy_doc_promotes_internal_page_breaks_without_duplicating_section_breaks() {
        let single_text = "before\u{000c}after\r";
        let single_end = single_text.encode_utf16().count() as u32;
        let single = Document::open(&legacy_doc_with_section_page_grpprls(
            single_text,
            &[0, single_end],
            &[&[]],
        ))
        .unwrap()
        .model();
        let [Block::Paragraph(before), Block::PageBreak, Block::Paragraph(after)] =
            single.blocks.as_slice()
        else {
            panic!(
                "manual page break must split the legacy paragraph: {:?}",
                single.blocks
            );
        };
        assert_eq!(before.text(), "before");
        assert_eq!(after.text(), "after");

        let first_section = "first\u{000c}";
        let final_section = "second\u{000c}third\r";
        let combined = format!("{first_section}{final_section}");
        let first_end = first_section.encode_utf16().count() as u32;
        let combined_end = combined.encode_utf16().count() as u32;
        let sectioned = Document::open(&legacy_doc_with_section_page_grpprls(
            &combined,
            &[0, first_end, combined_end],
            &[&[], &[]],
        ))
        .unwrap()
        .model();
        let [Block::Paragraph(first), Block::SectionBreak(_), Block::Paragraph(second), Block::PageBreak, Block::Paragraph(third)] =
            sectioned.blocks.as_slice()
        else {
            panic!(
                "section terminator and manual page break must stay distinct: {:?}",
                sectioned.blocks
            );
        };
        assert_eq!(first.text(), "first");
        assert_eq!(second.text(), "second");
        assert_eq!(third.text(), "third");

        let main = "main\u{000c}body\r";
        let footnote = "note\u{000c}body\r";
        let stories_text = format!("{main}{footnote}");
        let main_len = main.encode_utf16().count() as u32;
        let footnote_len = footnote.encode_utf16().count() as u32;
        let stories = Document::open(&synth_doc_with_ccp_and_tables(
            &stories_text,
            "",
            0x00C1,
            0,
            0,
            [main_len, footnote_len, 0, 0, 0, 0],
            SyntheticDocTables::default(),
        ))
        .unwrap()
        .model();
        let [Block::Paragraph(main_before), Block::PageBreak, Block::Paragraph(main_after), Block::Paragraph(note)] =
            stories.blocks.as_slice()
        else {
            panic!(
                "only the main story page break may be promoted: {:?}",
                stories.blocks
            );
        };
        assert_eq!(main_before.text(), "main");
        assert_eq!(main_after.text(), "body");
        assert_eq!(note.text(), "note\nbody");
    }

    fn synthetic_paragraph_stylesheet_grpprl(properties: &[u8]) -> Vec<u8> {
        synthetic_paragraph_stylesheet_from_styles(&[
            (0, 0, 0x0FFF, "Normal", &[]),
            (1, 0x0FFE, 0, "Pagination", properties),
        ])
    }

    fn synthetic_paragraph_stylesheet_from_styles(
        styles: &[(u16, u16, u16, &str, &[u8])],
    ) -> Vec<u8> {
        fn push_style(
            stylesheet: &mut Vec<u8>,
            istd: u16,
            sti: u16,
            base: u16,
            name: &str,
            properties: &[u8],
        ) {
            let mut std = vec![0u8; 10];
            std[0..2].copy_from_slice(&(sti & 0x0FFF).to_le_bytes());
            std[2..4].copy_from_slice(&(1 | ((base & 0x0FFF) << 4)).to_le_bytes());
            std[4..6].copy_from_slice(&2u16.to_le_bytes());

            let name_units: Vec<u16> = name.encode_utf16().collect();
            std.extend_from_slice(&(name_units.len() as u16).to_le_bytes());
            for unit in name_units {
                std.extend_from_slice(&unit.to_le_bytes());
            }
            std.extend_from_slice(&0u16.to_le_bytes());

            let mut papx = Vec::with_capacity(2 + properties.len());
            papx.extend_from_slice(&istd.to_le_bytes());
            papx.extend_from_slice(properties);
            std.extend_from_slice(&(papx.len() as u16).to_le_bytes());
            std.extend_from_slice(&papx);
            if papx.len() % 2 == 1 {
                std.push(0);
            }
            std.extend_from_slice(&0u16.to_le_bytes());

            let cb_std = std.len() as u16;
            std[6..8].copy_from_slice(&cb_std.to_le_bytes());
            stylesheet.extend_from_slice(&cb_std.to_le_bytes());
            stylesheet.extend_from_slice(&std);
        }

        let mut stylesheet = vec![0u8; 20];
        stylesheet[0..2].copy_from_slice(&18u16.to_le_bytes());
        stylesheet[2..4].copy_from_slice(&(styles.len() as u16).to_le_bytes());
        stylesheet[4..6].copy_from_slice(&10u16.to_le_bytes());
        stylesheet[6..8].copy_from_slice(&1u16.to_le_bytes());
        for &(istd, sti, base, name, properties) in styles {
            push_style(&mut stylesheet, istd, sti, base, name, properties);
        }
        stylesheet
    }
}
