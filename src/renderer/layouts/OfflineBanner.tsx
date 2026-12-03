import { Button } from '@heroui/react';
import { X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useState } from 'react';
import {
  CheckingIcon,
  LimitedIcon,
  OfflineIcon,
  OnlineIcon,
} from '../design/WaveIcons';
import { checkNow, useConnection } from '../lib/connection';
import { useMotion } from '../lib/useTheme';
import { bannerFor, nextChangeIn, type BannerKind } from './offlineBannerRules';

const LOOK: Record<
  BannerKind,
  { Icon: typeof OfflineIcon; tint: string; icon: string }
> = {
  checking: { Icon: CheckingIcon, tint: 'bg-sunken', icon: 'text-muted' },
  offline: { Icon: OfflineIcon, tint: 'bg-danger-soft', icon: 'text-danger' },
  limited: { Icon: LimitedIcon, tint: 'bg-warning-soft', icon: 'text-warning' },
  back: { Icon: OnlineIcon, tint: 'bg-success-soft', icon: 'text-success' },
};

/**
 * DESIGN.md › Offline banner: a strip above the player while wavebit can't
 * reach the internet. Checking shows only after 2 s, Offline counts the
 * minutes, Back online stays 3 s. Try again checks at once; × hides it until
 * the connection is back, so the next drop shows again.
 */
export function OfflineBanner({ floating = false }: { floating?: boolean }) {
  const net = useConnection();
  const level = useMotion();
  // Only wakes the page when the words would change (the 2 s and 3 s marks, each minute).
  const [tick, setTick] = useState(0);
  const [hidden, setHidden] = useState(false);
  const [trying, setTrying] = useState(false);

  // The × lasts until the connection is back.
  useEffect(() => {
    if (net.state === 'online') setHidden(false);
  }, [net.state]);

  useEffect(() => {
    const wait = nextChangeIn(net, Date.now());
    if (wait === null) return;
    const timer = setTimeout(() => setTick((n) => n + 1), wait + 20);
    return () => clearTimeout(timer);
  }, [net, tick]);

  const banner = bannerFor(net, Date.now(), hidden);
  const slide =
    level === 'off'
      ? { duration: 0 }
      : {
          duration: level === 'reduced' ? 0.12 : 0.18,
          ease: 'easeOut' as const,
        };

  const retry = () => {
    if (trying) return;
    setTrying(true);
    void checkNow().finally(() => setTrying(false));
  };

  return (
    <AnimatePresence initial={false}>
      {banner && (
        <motion.div
          key="offline-banner"
          initial={{ opacity: 0, y: level === 'full' ? 8 : 0 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: level === 'full' ? 8 : 0 }}
          transition={slide}
          className={floating ? 'pointer-events-auto' : 'shrink-0 px-3 pt-2'}
        >
          <div
            role="status"
            aria-live="polite"
            className={`flex min-h-12 items-center gap-3 rounded-xl py-1.5 pr-1.5 pl-3 transition-colors ${LOOK[banner.kind].tint} ${floating ? 'shadow-overlay' : ''}`}
          >
            {(() => {
              const { Icon, icon } = LOOK[banner.kind];
              return (
                <Icon size={20} className={`shrink-0 ${icon}`} aria-hidden />
              );
            })()}
            <span className="flex min-w-0 flex-1 flex-col">
              <span className="truncate text-sm font-semibold">
                {banner.title}
              </span>
              <span className="truncate text-xs text-muted">{banner.line}</span>
            </span>
            {banner.retry && (
              <Button
                size="sm"
                variant="secondary"
                isPending={trying}
                onPress={retry}
                className="shrink-0 rounded-full"
              >
                Try again
              </Button>
            )}
            {banner.kind !== 'back' && (
              <Button
                isIconOnly
                size="sm"
                variant="ghost"
                aria-label="Hide until the connection drops again"
                onPress={() => setHidden(true)}
                className="shrink-0 rounded-full text-muted"
              >
                <X size={16} aria-hidden />
              </Button>
            )}
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
