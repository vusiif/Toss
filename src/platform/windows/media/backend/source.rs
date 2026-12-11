//! Media source resolution, stream selection and topology assembly.

use std::path::Path;

use windows::Win32::Foundation::HWND;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaSource, IMFPresentationDescriptor, IMFStreamDescriptor, IMFTopology, MF_OBJECT_TYPE,
    MF_PD_DURATION, MF_RESOLUTION_MEDIASOURCE, MF_TOPOLOGY_OUTPUT_NODE,
    MF_TOPOLOGY_SOURCESTREAM_NODE, MF_TOPONODE_NOSHUTDOWN_ON_REMOVE,
    MF_TOPONODE_PRESENTATION_DESCRIPTOR, MF_TOPONODE_SOURCE, MF_TOPONODE_STREAM_DESCRIPTOR,
    MFCreateAudioRendererActivate, MFCreateSourceResolver, MFCreateTopology, MFCreateTopologyNode,
    MFCreateVideoRendererActivate, MFMediaType_Audio, MFMediaType_Video,
};
use windows::core::{IUnknown, Interface, PCWSTR};

use super::super::failed;
use crate::core::error::TossError;

/// A media source for `path`, opened through MF's source resolver.
///
/// This is the step that decides whether the file *is* something this
/// machine can open — and, because dispatch already decided the file claims
/// to be media (§6), a refusal here says the bytes do not match the claim,
/// which is what `from_hresult` has to translate.
pub(super) fn open_source(path: &Path) -> Result<IMFMediaSource, TossError> {
    let wide = wide_path(path)?;

    // SAFETY: a factory creation that takes no pointers at all; the resolver
    // is owned by this function and released when it drops.
    let resolver = unsafe { MFCreateSourceResolver() }
        .map_err(|err| failed(path, "create a media source resolver", err))?;

    let mut object_type = MF_OBJECT_TYPE(0);
    let mut object: Option<IUnknown> = None;

    // SAFETY: `wide` is a NUL-terminated buffer owned by this function; the
    // out-parameters point at local storage; no properties bag means "none",
    // which the resolver accepts.
    unsafe {
        // The flag the API *requires*: Microsoft Learn states dwFlags "must
        // contain either MF_RESOLUTION_MEDIASOURCE or
        // MF_RESOLUTION_BYTESTREAM", and the documented example passes the
        // former. Zero worked for some containers and not others — measured
        // against the corpus below — so this is not a formality.
        resolver.CreateObjectFromURL(
            PCWSTR(wide.as_ptr()),
            MF_RESOLUTION_MEDIASOURCE.0 as u32,
            None,
            &mut object_type,
            &mut object,
        )
    }
    .map_err(|err| failed(path, "open the media file", err))?;

    let object = object.ok_or_else(|| {
        TossError::other("media foundation opened the file but produced no source")
    })?;

    object
        .cast::<IMFMediaSource>()
        .map_err(|_| TossError::other("media foundation produced something that is not a source"))
}

/// One stream P7-B will carry, and whether it needs the video renderer.
///
/// Planned rather than performed: the caller decides where the video
/// renderer's window comes from before any node is built, because a file
/// with video in it is the whole reason a window exists (D2: an audio-only
/// file gets no dummy window).
#[derive(Clone, Debug)]
pub(super) struct PlannedStream {
    pub(super) index: u32,
    pub(super) video: bool,
}

/// Decide which streams this file will play, and select exactly those.
///
/// Every stream starts deselected — including subtitle and data streams this
/// milestone will not connect — so the topology never has a selected stream
/// waiting for a sink nobody built. What is left selected is video and audio
/// only, which is what `topology` then connects.
///
/// Returns the presentation descriptor alongside the plan: the topology
/// needs it, and it belongs to the same decision.
pub(super) fn probe(
    path: &Path,
    source: &IMFMediaSource,
) -> Result<(IMFPresentationDescriptor, Vec<PlannedStream>, u64), TossError> {
    // SAFETY: `source` is a live object borrowed from the caller; every call
    // returns a `Result`; the descriptor handed back is a referenced
    // interface MF gives us ownership of.
    unsafe {
        let descriptor = source
            .CreatePresentationDescriptor()
            .map_err(|err| failed(path, "read the presentation descriptor", err))?;

        // How long this presentation is, for clamping a seek into it. A
        // source that does not answer gets u64::MAX, which is the same
        // as no clamp at all — the honest default when the length is
        // genuinely unknown, and every format in the corpus answers.
        let duration = descriptor.GetUINT64(&MF_PD_DURATION).unwrap_or(u64::MAX);

        let count = descriptor
            .GetStreamDescriptorCount()
            .map_err(|err| failed(path, "count the streams", err))?;

        for index in 0..count {
            descriptor
                .DeselectStream(index)
                .map_err(|err| failed(path, "clear a stream selection", err))?;
        }

        let mut planned: Vec<PlannedStream> = Vec::new();
        for index in 0..count {
            let stream = stream_descriptor(path, &descriptor, index)?;
            let handler = stream
                .GetMediaTypeHandler()
                .map_err(|err| failed(path, "read a stream's media types", err))?;
            let major = handler
                .GetMajorType()
                .map_err(|err| failed(path, "read a stream's kind", err))?;

            let video = if major == MFMediaType_Video {
                true
            } else if major == MFMediaType_Audio {
                false
            } else {
                // Subtitles, data, unknown kinds: not selected, not
                // connected — not this milestone's problem.
                continue;
            };

            descriptor
                .SelectStream(index)
                .map_err(|err| failed(path, "select a stream", err))?;
            planned.push(PlannedStream { index, video });
        }

        if planned.is_empty() {
            return Err(TossError::UnsupportedFormat(path.to_path_buf()));
        }

        Ok((descriptor, planned, duration))
    }
}

/// One stream's descriptor, out of the presentation descriptor.
///
/// Its own function because every source node needs one and MF counts the
/// misses separately (`MF_E_TOPO_MISSING_STREAM_DESCRIPTOR`, measured in
/// P7-A) — one place to get it right.
fn stream_descriptor(
    path: &Path,
    descriptor: &IMFPresentationDescriptor,
    index: u32,
) -> Result<IMFStreamDescriptor, TossError> {
    let mut selected = windows::core::BOOL(0);
    let mut stream: Option<IMFStreamDescriptor> = None;

    // SAFETY: the descriptor is live for this call, `selected` is local
    // storage the call fills in, and the interface comes back inside a
    // `Result`.
    unsafe {
        descriptor
            .GetStreamDescriptorByIndex(index, &mut selected, &mut stream)
            .map_err(|err| failed(path, "read a stream descriptor", err))?;
    }

    stream.ok_or_else(|| TossError::other("a selected stream has no descriptor"))
}

/// The topology for the planned streams: one source node and one sink per
/// stream, each pair connected on its own.
///
/// `video_window` is the EVR's target — `MFCreateVideoRendererActivate`
/// takes an hwnd, because there is no video without a window somewhere — and
/// the caller supplies it only for a file that actually has video, which is
/// how an audio-only play stays windowless (D2).
///
/// Each source node represents *one* stream: that is MF's model, not a
/// choice — a node carries a single stream descriptor and a single stream
/// id, so N streams mean N nodes, all pointing at the same media source and
/// the same presentation descriptor.
pub(super) fn topology(
    path: &Path,
    source: &IMFMediaSource,
    descriptor: &IMFPresentationDescriptor,
    planned: &[PlannedStream],
    video_window: Option<HWND>,
) -> Result<IMFTopology, TossError> {
    // SAFETY: everything built here is local — the topology and every node
    // outlive these calls — while `source`, `descriptor` and each stream
    // descriptor are borrowed only for attachments the topology keeps its
    // own references to. Every call returns a `Result`, so an error anywhere
    // unwinds with nothing published to MF.
    unsafe {
        let topology = MFCreateTopology().map_err(|err| failed(path, "create a topology", err))?;

        for stream in planned {
            let stream_descriptor = stream_descriptor(path, descriptor, stream.index)?;

            // The stream's own first media type, offered at both ends of the
            // connection. P7-A's single-stream topology resolved without it;
            // a multi-track file did not (MF_E_TOPO_CODEC_NOT_FOUND, measured
            // against tone.mp4 and probe-both.mp4) — with two streams in the
            // source, resolution wants a preference per port pair rather than
            // an open question at each one.
            let handler = stream_descriptor
                .GetMediaTypeHandler()
                .map_err(|err| failed(path, "read a stream's media types", err))?;
            let media_type = handler
                .GetMediaTypeByIndex(0)
                .map_err(|err| failed(path, "read a stream's media type", err))?;

            let source_node = MFCreateTopologyNode(MF_TOPOLOGY_SOURCESTREAM_NODE)
                .map_err(|err| failed(path, "create a source node", err))?;
            source_node
                .SetUnknown(&MF_TOPONODE_SOURCE, source)
                .map_err(|err| failed(path, "attach the source", err))?;
            source_node
                .SetUnknown(&MF_TOPONODE_PRESENTATION_DESCRIPTOR, descriptor)
                .map_err(|err| failed(path, "attach the presentation descriptor", err))?;
            source_node
                .SetUnknown(&MF_TOPONODE_STREAM_DESCRIPTOR, &stream_descriptor)
                .map_err(|err| failed(path, "attach the stream descriptor", err))?;
            // No MF_TOPONODE_STREAMID here, and that is the point: the
            // official source-node set is exactly three attributes — SOURCE,
            // PRESENTATION_DESCRIPTOR, STREAM_DESCRIPTOR ("Creating Source
            // Nodes", Microsoft Learn) — and which stream this node stands
            // for is already carried by the *stream descriptor*. The PD index
            // that used to sit here was a fourth attribute nobody asked for.
            topology
                .AddNode(&source_node)
                .map_err(|err| failed(path, "add the source to the topology", err))?;

            source_node
                .SetOutputPrefType(0, &media_type)
                .map_err(|err| failed(path, "offer the stream's media type", err))?;

            let activate = if stream.video {
                let window = video_window.ok_or_else(|| {
                    TossError::other("a video stream reached a topology with no window for it")
                })?;
                MFCreateVideoRendererActivate(window)
                    .map_err(|err| failed(path, "reach the video renderer", err))?
            } else {
                MFCreateAudioRendererActivate()
                    .map_err(|err| failed(path, "reach the audio renderer", err))?
            };

            let output_node = MFCreateTopologyNode(MF_TOPOLOGY_OUTPUT_NODE)
                .map_err(|err| failed(path, "create an output node", err))?;
            output_node
                .SetObject(&activate)
                .map_err(|err| failed(path, "attach a renderer", err))?;
            // No MF_TOPONODE_STREAMID on the output node either — the bug
            // this milestone spent its experiments on. On an *output* node
            // that attribute names the *stream sink's* identifier, not the
            // source stream's, and omitting it means "stream sink 0"
            // ("Creating Output Nodes", Microsoft Learn). Every renderer
            // here — EVR and the audio renderer alike — is a fixed-sink
            // device with sink 0 only: handing it a PD index of 1 asked for
            // a sink that does not exist, which surfaced as
            // MF_E_STREAMSINKS_FIXED or MF_E_TOPO_CODEC_NOT_FOUND depending
            // on the container. The experiment matrix's two "independent
            // failure modes" were one mistake: PD index, source stream id
            // and sink id are three numbering domains sharing one attribute
            // name, and only the middle one belongs to a source node.
            // The renderer belongs to the system (the video one to the
            // window), not to this topology — MF's requirement for shared
            // sinks, as in P7-A.
            output_node
                .SetUINT32(&MF_TOPONODE_NOSHUTDOWN_ON_REMOVE, 1)
                .map_err(|err| failed(path, "mark the renderer as shared", err))?;
            topology
                .AddNode(&output_node)
                .map_err(|err| failed(path, "add the renderer to the topology", err))?;

            output_node
                .SetInputPrefType(0, &media_type)
                .map_err(|err| failed(path, "state the renderer's input type", err))?;

            // Port 0 on both ends: this source node *is* one stream, so its
            // only output is that stream, and the sink's only input is the
            // one it was built for.
            source_node
                .ConnectOutput(0, &output_node, 0)
                .map_err(|err| failed(path, "connect a stream to its renderer", err))?;
        }

        Ok(topology)
    }
}

/// The path as MF wants it: a NUL-terminated UTF-16 buffer.
///
/// Same rule as `decode.rs` widened paths (§22): a Windows path already *is*
/// UTF-16, so this widens rather than converts, and an interior NUL is
/// refused rather than truncated at the first one (§23).
fn wide_path(path: &Path) -> Result<Vec<u16>, TossError> {
    use std::os::windows::ffi::OsStrExt;

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();

    if wide.contains(&0) {
        return Err(TossError::invalid_arguments(format!(
            "path cannot be opened: {}",
            path.display()
        )));
    }
    wide.push(0);

    Ok(wide)
}
