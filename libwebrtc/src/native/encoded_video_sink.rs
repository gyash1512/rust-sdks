// Copyright 2026 LiveKit, Inc.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! A received video track's frames still encoded, exactly as the sender's encoder made
//! them: what WebRTC hands its decoder, after E2EE decryption and after the jitter buffer.
//! Every frame is decodable given the ones delivered before it, so they can be stored as
//! they are, without decoding and encoding again. The track is still decoded as usual.

use std::sync::Arc;

use cxx::SharedPtr;
use webrtc_sys::encoded_video_sink as sys_evs;

use crate::{video_frame::VideoRotation, video_track::RtcVideoTrack};

/// The codec an encoded frame is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodedVideoCodec {
    Vp8,
    Vp9,
    Av1,
    H264,
    H265,
    Unknown,
}

/// What WebRTC knows about one encoded frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodedFrameInfo {
    /// The codec the frame is in.
    pub codec: EncodedVideoCodec,
    /// Whether the frame decodes on its own; any other frame needs the ones before it.
    pub key_frame: bool,
    /// The encoded size as WebRTC knows it; 0x0 when it does not.
    pub width: u32,
    pub height: u32,
    /// WebRTC's render time for the frame, on its own monotonic clock.
    pub render_time_us: i64,
    /// How the picture is to be turned for display, when the sender says.
    pub rotation: Option<VideoRotation>,
}

/// Called on WebRTC's decode thread, once per frame. It must return quickly (copy what it
/// keeps and hand it on), must not panic (that aborts the process), and must not stop the
/// sink or ask for a key frame from inside the call.
pub trait EncodedFrameObserver: Send + Sync {
    /// One frame: what is known about it, and its bytes as the sender's encoder made them.
    fn on_encoded_frame(&self, info: &EncodedFrameInfo, data: &[u8]);
}

/// Delivers a received track's encoded frames to an observer from creation until it is
/// stopped or dropped. Registering asks the sender for a key frame, so the first frame
/// delivered after it is normally one.
pub struct NativeEncodedVideoSink {
    sys_handle: SharedPtr<sys_evs::ffi::NativeEncodedVideoSink>,
    _track: RtcVideoTrack,
}

impl NativeEncodedVideoSink {
    /// `None` when the track's source cannot output encoded frames: only a received
    /// track's can.
    pub fn new(track: &RtcVideoTrack, observer: Arc<dyn EncodedFrameObserver>) -> Option<Self> {
        let media = track.sys_handle();
        if media.is_null() {
            return None;
        }
        let wrapper = sys_evs::EncodedVideoSinkWrapper::new(Arc::new(Forward(observer)));
        let sys_handle = sys_evs::ffi::new_native_encoded_video_sink(&media, Box::new(wrapper));
        (!sys_handle.is_null()).then(|| Self { sys_handle, _track: track.clone() })
    }

    /// Asks the sender for a key frame (a PLI, through the SFU, which may throttle it).
    /// The sender then sends one to everyone receiving the track, so ask sparingly.
    pub fn request_key_frame(&self) {
        self.sys_handle.request_key_frame();
    }

    /// Stops the frames. When this returns, the observer is not being called and will not
    /// be again. Idempotent; dropping stops too.
    pub fn stop(&self) {
        self.sys_handle.stop();
    }
}

impl Drop for NativeEncodedVideoSink {
    fn drop(&mut self) {
        self.sys_handle.stop();
    }
}

struct Forward(Arc<dyn EncodedFrameObserver>);

impl sys_evs::EncodedVideoSink for Forward {
    fn on_encoded_frame(&self, info: &sys_evs::ffi::ReceivedFrameInfo, data: &[u8]) {
        let codec = match info.codec {
            sys_evs::ffi::ReceivedVideoCodec::VP8 => EncodedVideoCodec::Vp8,
            sys_evs::ffi::ReceivedVideoCodec::VP9 => EncodedVideoCodec::Vp9,
            sys_evs::ffi::ReceivedVideoCodec::AV1 => EncodedVideoCodec::Av1,
            sys_evs::ffi::ReceivedVideoCodec::H264 => EncodedVideoCodec::H264,
            sys_evs::ffi::ReceivedVideoCodec::H265 => EncodedVideoCodec::H265,
            _ => EncodedVideoCodec::Unknown,
        };
        let rotation = match info.rotation {
            0 => Some(VideoRotation::VideoRotation0),
            90 => Some(VideoRotation::VideoRotation90),
            180 => Some(VideoRotation::VideoRotation180),
            270 => Some(VideoRotation::VideoRotation270),
            _ => None,
        };
        let info = EncodedFrameInfo {
            codec,
            key_frame: info.key_frame,
            width: info.width,
            height: info.height,
            render_time_us: info.render_time_us,
            rotation,
        };
        self.0.on_encoded_frame(&info, data);
    }
}
