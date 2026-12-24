// Keep one write in flight and only the latest pending workspace snapshot.
export function createWorkspacePersistence(
  write: (snapshot: string) => Promise<void>,
  onError: (error: unknown) => void,
) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pending: (() => string) | undefined;
  let active: Promise<void> | undefined;
  let saved: string | undefined;

  function clearTimer() {
    clearTimeout(timer);
    timer = undefined;
  }

  async function drain(): Promise<void> {
    if (active) {
      await active;
      return drain();
    }
    if (pending === undefined) return;
    const snapshot = pending;
    const data = snapshot();
    pending = undefined;
    if (data === saved) return;
    active = write(data)
      .then(() => {
        saved = data;
      })
      .catch((error: unknown) => {
        pending ??= snapshot;
        throw error;
      })
      .finally(() => {
        active = undefined;
      });
    await active;
    return drain();
  }

  return {
    schedule(snapshot: () => string) {
      pending = snapshot;
      clearTimer();
      timer = setTimeout(() => {
        timer = undefined;
        void drain().catch(onError);
      }, 300);
    },
    flush(snapshot: () => string) {
      clearTimer();
      pending = snapshot;
      return drain();
    },
  };
}
