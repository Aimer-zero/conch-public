/** Normalize any thrown value into a readable message string. */
export function errMsg(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
