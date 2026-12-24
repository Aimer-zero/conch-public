// Explicit close/update actions await these writes; a lost connection is irrelevant to local drafts.
const editors = new Set<{ sid: string; flush: () => Promise<void> }>();
// Survives editor remounts; reads and deletes must follow earlier writes too.
const draftOperations = new Map<string, Promise<void>>();
export function queueEditorDraft<T>(key: string, operation: () => Promise<T>): Promise<T> {
  const result = (draftOperations.get(key) ?? Promise.resolve()).then(operation);
  const tail = result.then(
    () => {},
    () => {},
  );
  draftOperations.set(key, tail);
  void tail.then(() => {
    if (draftOperations.get(key) === tail) draftOperations.delete(key);
  });
  return result;
}

export async function waitForEditorDraft(key: string) {
  while (draftOperations.has(key)) await draftOperations.get(key);
}
export function registerEditorDraft(sid: string, flush: () => Promise<void>) {
  const editor = { sid, flush };
  editors.add(editor);
  return () => {
    editors.delete(editor);
  };
}
export async function flushEditorDrafts(sid?: string) {
  await Promise.all(
    [...editors].filter((editor) => !sid || editor.sid === sid).map((editor) => editor.flush()),
  );
}
