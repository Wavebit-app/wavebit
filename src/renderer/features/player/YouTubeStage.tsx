import {
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
} from 'react';
import { currentUi, setUi } from '../../app/ui';
import { useSizeClass } from '../../lib/useBreakpoint';
import {
  directAudioElement,
  player,
  useDirectVideo,
  usePlayer,
  useStreaming,
} from './player';
import { BACKDROP_MASK, useVideoStage } from './videoStage';
import { youtubeEmbed } from './youtubeEmbed';

/** Off screen the player keeps a real size, and keeps playing. */
const OFF_SCREEN: CSSProperties = {
  left: -10_000,
  top: 0,
  width: 356,
  height: 200,
};
const MASKS: Record<string, string> = {
  hero: BACKDROP_MASK,
  strip: 'linear-gradient(#000 62%, transparent)',
};

interface Placement {
  rect: DOMRect;
  /** How much of the surface has scrolled out of its column, top and bottom. */
  clipTop: number;
  clipBottom: number;
}

/** The live box of the surface the video is placed over, followed every frame while shown. */
function useSurfaceBox(surface: HTMLElement | null, active: boolean) {
  const [box, setBox] = useState<Placement | null>(null);
  useEffect(() => {
    if (!surface || !active) {
      setBox(null);
      return;
    }
    const column = surface.closest('[data-video-scroll]');
    let frame = 0;
    let last = '';
    const follow = () => {
      const rect = surface.getBoundingClientRect();
      const bounds = column?.getBoundingClientRect();
      const clipTop = bounds ? Math.max(0, bounds.top - rect.top) : 0;
      const clipBottom = bounds ? Math.max(0, rect.bottom - bounds.bottom) : 0;
      const key = `${rect.x}|${rect.y}|${rect.width}|${rect.height}|${clipTop}|${clipBottom}`;
      if (key !== last) {
        last = key;
        setBox({ rect, clipTop, clipBottom });
      }
      frame = requestAnimationFrame(follow);
    };
    follow();
    return () => cancelAnimationFrame(frame);
  }, [surface, active]);
  return box;
}

/** A 16:9 box that covers `rect`, centred, as a video backdrop is cropped. */
function coverBox(rect: DOMRect): CSSProperties {
  const width = Math.max(rect.width, (rect.height * 16) / 9);
  const height = (width * 9) / 16;
  return {
    position: 'absolute',
    width,
    height,
    left: (rect.width - width) / 2,
    top: (rect.height - height) / 2,
  };
}

function DirectVideoPicture({
  url,
  leaseId,
  backdrop,
  placement,
}: {
  url: string;
  leaseId: string | null;
  backdrop: boolean;
  placement: Placement | null;
}) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const syncRef = useRef<(() => void) | null>(null);
  const [rendered, setRendered] = useState(false);
  const position = usePlayer((s) => s.position);
  const playing = usePlayer((s) => s.playing);
  const loading = usePlayer((s) => s.loading);
  const seekRevision = usePlayer((s) => s.seekRevision);
  const readClock = useEffectEvent(() => ({
    position,
    playing,
    loading,
    seekRevision,
  }));

  useLayoutEffect(() => {
    const video = videoRef.current;
    const audio = directAudioElement();
    if (!video || !audio) return;

    const audioSource = audio.src;
    let active = true;
    // A timeupdate can clear the player's loading flag before audio resumes.
    let waiting = false;
    let aligned = false;
    let visible = false;
    let lastSeek = readClock().seekRevision;
    let playAttempt: Promise<void> | null = null;
    const isCurrent = () =>
      active && directAudioElement() === audio && audio.src === audioSource;
    const showFrame = (show: boolean) => {
      if (visible === show) return;
      visible = show;
      setRendered(show);
    };
    const pause = () => {
      playAttempt = null;
      if (!video.paused) video.pause();
    };
    const audioHeld = ({ playing, loading }: ReturnType<typeof readClock>) =>
      !playing ||
      loading ||
      waiting ||
      audio.paused ||
      audio.seeking ||
      audio.ended ||
      audio.readyState < HTMLMediaElement.HAVE_FUTURE_DATA;
    const failed = () => {
      if (isCurrent()) player.directVideoFailed(leaseId);
    };
    const sync = (force = false) => {
      if (!isCurrent()) return;
      const clock = readClock();
      const requestedSeek = lastSeek !== clock.seekRevision;
      if (force || requestedSeek) aligned = false;
      lastSeek = clock.seekRevision;
      const hold = audioHeld(clock);
      if (hold || !aligned) pause();
      if (video.readyState < HTMLMediaElement.HAVE_METADATA) return;

      // The requested time is available even while the audio is still loading.
      const audioTime =
        requestedSeek || audio.readyState < HTMLMediaElement.HAVE_METADATA
          ? clock.position
          : audio.currentTime;
      const end = Number.isFinite(video.duration) ? video.duration : Infinity;
      const target = Math.min(end, Math.max(0, audioTime));
      const drift = video.currentTime - target;
      const tolerance = !aligned ? 0.001 : hold ? 0.025 : 0.45;
      if ((!aligned || hold || !video.seeking) && Math.abs(drift) > tolerance) {
        pause();
        showFrame(false);
        video.playbackRate = audio.playbackRate;
        video.currentTime = target;
        aligned = true;
        return;
      }
      if (video.seeking) return;
      aligned = true;
      if (video.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA)
        showFrame(true);
      video.playbackRate =
        !hold && Math.abs(drift) > 0.025
          ? audio.playbackRate * (1 + Math.max(-0.1, Math.min(0.1, -drift)))
          : audio.playbackRate;
      if (
        hold ||
        video.ended ||
        !video.paused ||
        playAttempt ||
        video.readyState < HTMLMediaElement.HAVE_FUTURE_DATA
      )
        return;

      const attempt = video.play();
      playAttempt = attempt;
      void attempt.then(
        () => {
          if (playAttempt === attempt) playAttempt = null;
        },
        (error: unknown) => {
          if (playAttempt !== attempt || !isCurrent()) return;
          playAttempt = null;
          if (error instanceof DOMException && error.name === 'AbortError')
            return;
          if (!audioHeld(readClock())) failed();
        },
      );
    };
    const update = () => sync();
    const onAudioWaiting = () => {
      waiting = true;
      sync();
    };
    const onAudioPlaying = () => {
      waiting = false;
      sync();
    };
    const onAudioSeeking = () => sync(true);
    const audioEvents = [
      'loadedmetadata',
      'play',
      'pause',
      'seeked',
      'ratechange',
      'ended',
    ];
    const videoEvents = ['loadedmetadata', 'loadeddata', 'seeked', 'canplay'];
    for (const event of audioEvents) audio.addEventListener(event, update);
    for (const event of videoEvents) video.addEventListener(event, update);
    audio.addEventListener('waiting', onAudioWaiting);
    audio.addEventListener('playing', onAudioPlaying);
    audio.addEventListener('seeking', onAudioSeeking);
    video.addEventListener('error', failed);
    syncRef.current = update;

    video.defaultMuted = true;
    video.muted = true;
    video.volume = 0;
    video.src = url;
    video.load();
    const timer = window.setInterval(update, 250);
    return () => {
      active = false;
      syncRef.current = null;
      window.clearInterval(timer);
      for (const event of audioEvents) audio.removeEventListener(event, update);
      for (const event of videoEvents) video.removeEventListener(event, update);
      audio.removeEventListener('waiting', onAudioWaiting);
      audio.removeEventListener('playing', onAudioPlaying);
      audio.removeEventListener('seeking', onAudioSeeking);
      video.removeEventListener('error', failed);
      pause();
      video.removeAttribute('src');
      video.load();
    };
  }, [url, leaseId]);

  useLayoutEffect(() => {
    syncRef.current?.();
  }, [position, playing, loading, seekRevision]);

  return (
    <>
      {!rendered && <div aria-hidden className="absolute inset-0 bg-black" />}
      <video
        ref={videoRef}
        aria-label="Music video"
        tabIndex={-1}
        controls={false}
        disablePictureInPicture
        playsInline
        muted
        preload="auto"
        crossOrigin="anonymous"
        style={{
          ...(backdrop && placement ? coverBox(placement.rect) : {}),
          opacity: rendered ? 1 : 0,
          transition: rendered ? 'opacity 240ms ease-out' : undefined,
          objectFit: backdrop ? 'cover' : 'contain',
        }}
        className={backdrop ? '' : 'min-h-0 flex-1'}
      />
    </>
  );
}

/**
 * Where YouTube's embedded player lives (DESIGN.md › Player › Streams). It
 * takes the box of the surface showing it: the top of the Now playing drawer,
 * where it is a backdrop fading into the column, or the full-screen player.
 * With no surface it plays off screen. A video starting opens the drawer. The
 * iframe inside is created once, never moved.
 */
export function YouTubeStage() {
  const streaming = useStreaming();
  const compact = useSizeClass() === 'compact';
  const { surface, hidden } = useVideoStage();
  const direct = useDirectVideo();
  const placement = useSurfaceBox(surface, streaming && !hidden);
  const host = useCallback((el: HTMLDivElement | null) => {
    youtubeEmbed.attach(el);
  }, []);

  const directVisible = direct.active && !!surface && !hidden;

  // The video needs somewhere to be; a phone-width window keeps its one screen.
  const wantsDrawer = streaming && !hidden && !compact;
  useEffect(() => {
    if (wantsDrawer && !currentUi().panel) setUi({ panel: 'now' });
  }, [wantsDrawer]);

  const kind = surface?.dataset.videoBackdrop;
  const backdrop = !!kind && !!placement;
  const placed: CSSProperties = placement
    ? {
        left: placement.rect.x,
        top: placement.rect.y,
        width: placement.rect.width,
        height: placement.rect.height,
        ...(backdrop && {
          maskImage: MASKS[kind],
          clipPath: `inset(${placement.clipTop}px 0 ${placement.clipBottom}px 0${compact ? '' : ' round 8px 8px 0 0'})`,
        }),
      }
    : OFF_SCREEN;

  return (
    <section
      aria-label="YouTube Music video"
      aria-hidden={!streaming || hidden}
      style={placed}
      className={`fixed flex flex-col overflow-hidden bg-black ${backdrop ? 'pointer-events-none z-[15]' : 'z-50 rounded-md'} ${streaming ? '' : 'pointer-events-none invisible'}`}
    >
      <div
        ref={host}
        style={
          !direct.active && backdrop && placement
            ? coverBox(placement.rect)
            : undefined
        }
        className={`${direct.active ? 'hidden' : backdrop ? '' : 'min-h-0 flex-1'}`}
      />
      {directVisible && direct.url && (
        <DirectVideoPicture
          key={direct.url}
          url={direct.url}
          leaseId={direct.leaseId}
          backdrop={backdrop}
          placement={placement}
        />
      )}
    </section>
  );
}
