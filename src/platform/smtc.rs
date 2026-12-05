//! Windows 系统媒体控制：媒体键、音量浮层 / 快速设置与锁屏上的播放操作、歌曲信息和进度。

use std::sync::{Arc, atomic::{AtomicI64, Ordering}};

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs, SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, factory};

use crate::audio::PlayState;
use crate::player::nowplaying::NowPlaying;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Play,
    Pause,
    Next,
    Prev,
    Stop,
    Seek(f64),
}

struct Metadata {
    title: String,
    artist: String,
    album: String,
    // 保留 Arc，避免旧图片释放后新图片复用同一地址而漏更新。
    cover: Option<Arc<Vec<u8>>>,
}

impl Metadata {
    fn matches(&self, now: &NowPlaying) -> bool {
        self.title == now.title && self.artist == now.artist && self.album == now.album
            && match (&self.cover, &now.cover) {
                (Some(old), Some(new)) => Arc::ptr_eq(old, &new.raw),
                (None, None) => true,
                _ => false,
            }
    }
}

const TICKS_PER_SECOND: i64 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Timeline {
    position: i64,
    duration: i64,
}

impl Timeline {
    fn new(position: f64, duration: f64, seekable: bool) -> Self {
        if !seekable || !duration.is_finite() || duration <= 0.0 {
            return Self { position: 0, duration: 0 };
        }
        let position = if position.is_finite() { position.clamp(0.0, duration) } else { 0.0 };
        Self { position: (position * TICKS_PER_SECOND as f64) as i64, duration: (duration * TICKS_PER_SECOND as f64) as i64 }
    }

    fn key(self, playing: bool) -> (i64, i64) {
        // 暂停时可能在同一秒内精确拖动；只有连续播放才按秒节流。
        (if playing { self.position / TICKS_PER_SECOND * TICKS_PER_SECOND } else { self.position }, self.duration)
    }
}

fn playback_status(state: PlayState, has_media: bool) -> MediaPlaybackStatus {
    if !has_media {
        MediaPlaybackStatus::Closed
    } else {
        match state {
            PlayState::Stopped => MediaPlaybackStatus::Stopped,
            PlayState::Playing => MediaPlaybackStatus::Playing,
            PlayState::Paused => MediaPlaybackStatus::Paused,
        }
    }
}

pub struct Smtc {
    controls: SystemMediaTransportControls,
    token: i64,
    seek_token: i64,
    seek_duration: Arc<AtomicI64>,
    shown: Option<Metadata>,
    status: Option<MediaPlaybackStatus>,
    buttons: Option<(bool, bool, bool)>,
    timeline: Option<(i64, i64)>,
}

impl Smtc {
    /// 为主播放条创建；系统回调只投递命令，不访问界面状态。
    pub fn new(hwnd: HWND, on_button: impl Fn(Button) + Send + Sync + 'static) -> windows::core::Result<Self> {
        let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };
        controls.SetIsEnabled(false)?;
        controls.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
        let on_button = Arc::new(on_button);
        let on = on_button.clone();
        let handler = TypedEventHandler::<SystemMediaTransportControls, SystemMediaTransportControlsButtonPressedEventArgs>::new(
            move |_, args| {
                if let Some(a) = args.as_ref() {
                    let b = match a.Button()? {
                        SystemMediaTransportControlsButton::Play => Some(Button::Play),
                        SystemMediaTransportControlsButton::Pause => Some(Button::Pause),
                        SystemMediaTransportControlsButton::Next => Some(Button::Next),
                        SystemMediaTransportControlsButton::Previous => Some(Button::Prev),
                        SystemMediaTransportControlsButton::Stop => Some(Button::Stop),
                        _ => None,
                    };
                    if let Some(b) = b { on(b); }
                }
                Ok(())
            },
        );
        let token = controls.ButtonPressed(&handler)?;
        let seek_duration = Arc::new(AtomicI64::new(0));
        let limit = seek_duration.clone();
        let handler = TypedEventHandler::<SystemMediaTransportControls, PlaybackPositionChangeRequestedEventArgs>::new(
            move |_, args| {
                let duration = limit.load(Ordering::Acquire);
                if duration > 0 && let Some(args) = args.as_ref() {
                    let ticks = args.RequestedPlaybackPosition()?.Duration.clamp(0, duration);
                    on_button(Button::Seek(ticks as f64 / TICKS_PER_SECOND as f64));
                }
                Ok(())
            },
        );
        let seek_token = match controls.PlaybackPositionChangeRequested(&handler) {
            Ok(token) => token,
            Err(e) => {
                let _ = controls.RemoveButtonPressed(token);
                return Err(e);
            }
        };
        let smtc = Self { controls, token, seek_token, seek_duration, shown: None, status: None, buttons: None, timeline: None };
        smtc.controls.SetIsEnabled(true)?;
        Ok(smtc)
    }

    /// 按设置与实际可播放内容同步按钮；失败时保留旧缓存，下一次会重试。
    pub fn set_buttons(&mut self, play: bool, prev: bool, next: bool) -> windows::core::Result<()> {
        if self.buttons != Some((play, prev, next)) {
            let c = &self.controls;
            c.SetIsPlayEnabled(play)?;
            c.SetIsPauseEnabled(play)?;
            c.SetIsStopEnabled(play)?;
            c.SetIsPreviousEnabled(prev)?;
            c.SetIsNextEnabled(next)?;
            self.buttons = Some((play, prev, next));
        }
        Ok(())
    }

    /// 每帧调用；状态、信息有变化才提交，时间轴最多每秒更新一次。
    pub fn update(&mut self, state: PlayState, now: &NowPlaying, position: f64, duration: f64, radio: bool) -> windows::core::Result<()> {
        let has_media = now.track.is_some() || radio;
        let status = playback_status(state, has_media);
        let timeline = Timeline::new(position, duration, has_media && !radio && state != PlayState::Stopped);
        self.seek_duration.store(timeline.duration, Ordering::Release);
        if self.status != Some(status) {
            self.controls.SetPlaybackStatus(status)?;
            self.status = Some(status);
            self.timeline = None;
        }
        if self.shown.as_ref().is_none_or(|shown| !shown.matches(now)) {
            self.show(now)?;
            self.shown = Some(Metadata {
                title: now.title.clone(), artist: now.artist.clone(), album: now.album.clone(),
                cover: now.cover.as_ref().map(|cover| cover.raw.clone()),
            });
            self.timeline = None;
        }
        let timeline_key = timeline.key(state == PlayState::Playing);
        if self.timeline != Some(timeline_key) {
            let properties = SystemMediaTransportControlsTimelineProperties::new()?;
            properties.SetStartTime(TimeSpan { Duration: 0 })?;
            properties.SetMinSeekTime(TimeSpan { Duration: 0 })?;
            properties.SetEndTime(TimeSpan { Duration: timeline.duration })?;
            properties.SetMaxSeekTime(TimeSpan { Duration: timeline.duration })?;
            properties.SetPosition(TimeSpan { Duration: timeline.position })?;
            self.controls.UpdateTimelineProperties(&properties)?;
            self.timeline = Some(timeline_key);
        }
        Ok(())
    }

    fn show(&self, now: &NowPlaying) -> windows::core::Result<()> {
        let d = self.controls.DisplayUpdater()?;
        d.SetType(MediaPlaybackType::Music)?;
        let m = d.MusicProperties()?;
        m.SetTitle(&HSTRING::from(&now.title))?;
        m.SetArtist(&HSTRING::from(&now.artist))?;
        m.SetAlbumTitle(&HSTRING::from(&now.album))?;
        match now.cover.as_ref().map(|c| c.raw.as_slice()) {
            Some(bytes) if !bytes.is_empty() => {
                let stream = InMemoryRandomAccessStream::new()?;
                let w = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
                w.WriteBytes(bytes)?;
                w.StoreAsync()?.join()?;
                w.FlushAsync()?.join()?;
                let _ = w.DetachStream();
                d.SetThumbnail(&RandomAccessStreamReference::CreateFromStream(&stream)?)?;
            }
            _ => d.SetThumbnail(None::<&RandomAccessStreamReference>)?,
        }
        d.Update()
    }
}

impl Drop for Smtc {
    fn drop(&mut self) {
        self.seek_duration.store(0, Ordering::Release);
        let _ = self.controls.RemovePlaybackPositionChangeRequested(self.seek_token);
        let _ = self.controls.RemoveButtonPressed(self.token);
        let _ = self.controls.SetPlaybackStatus(MediaPlaybackStatus::Closed);
        let _ = self.controls.SetIsEnabled(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_track_is_not_reported_as_paused() {
        assert_eq!(playback_status(PlayState::Stopped, true), MediaPlaybackStatus::Stopped);
        assert_eq!(playback_status(PlayState::Paused, true), MediaPlaybackStatus::Paused);
        assert_eq!(playback_status(PlayState::Stopped, false), MediaPlaybackStatus::Closed);
    }

    #[test]
    fn timeline_clamps_positions_and_clears_live_or_invalid_duration() {
        assert_eq!(Timeline::new(-1.0, 120.0, true).position, 0);
        assert_eq!(Timeline::new(121.0, 120.0, true).position, 120 * TICKS_PER_SECOND);
        assert_eq!(Timeline::new(f64::NAN, 120.0, true).position, 0);
        for duration in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(Timeline::new(10.0, duration, true), Timeline { position: 0, duration: 0 });
        }
        assert_eq!(Timeline::new(10.0, 120.0, false), Timeline { position: 0, duration: 0 });
        let before = Timeline::new(30.1, 120.0, true);
        let after = Timeline::new(30.8, 120.0, true);
        assert_eq!(before.key(true), after.key(true));
        assert_ne!(before.key(false), after.key(false));
    }
}
