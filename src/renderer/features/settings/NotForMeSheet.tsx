import { Button } from '@heroui/react';
import { MicVocal, Music } from 'lucide-react';
import { SideOrBottomSheet } from '../../design/Sheet';
import { useTasteBlocked } from '../../lib/queries';

/** DESIGN.md › Settings › Suggestions: everything marked "Not for me", each with Bring back. */
export function NotForMeSheet({
  isOpen,
  onOpenChange,
}: {
  isOpen: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const blocked = useTasteBlocked().data ?? [];
  return (
    <SideOrBottomSheet
      isOpen={isOpen}
      onOpenChange={onOpenChange}
      title="Not for me"
    >
      <p className="text-sm text-muted">
        Suggestions leave these out. You can still play them yourself.
      </p>
      {blocked.length === 0 ? (
        <p className="mt-4 text-sm text-muted">
          Nothing yet. Choose Not for me on a song to leave it out of AutoPlay
          and your mixes.
        </p>
      ) : (
        <ul className="mt-3 flex flex-col gap-0.5">
          {blocked.map((b) => {
            const Icon = b.kind === 'artist' ? MicVocal : Music;
            return (
              <li
                key={`${b.kind}:${b.key}`}
                className="flex min-h-14 items-center gap-3"
              >
                <Icon size={16} aria-hidden className="shrink-0 text-muted" />
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate text-sm font-medium">{b.name}</span>
                  <span className="text-[0.8667rem] text-muted">
                    {b.kind === 'artist' ? 'Artist' : 'Song'}
                  </span>
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  onPress={() =>
                    void window.wavebit.taste.unblock({
                      kind: b.kind,
                      key: b.key,
                    })
                  }
                >
                  Bring back
                </Button>
              </li>
            );
          })}
        </ul>
      )}
    </SideOrBottomSheet>
  );
}
