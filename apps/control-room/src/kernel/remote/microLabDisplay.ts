// Older servers still use the infrastructure name in status text. Apply this
// only to system messages, never to log streams, names, paths or wire values.
export function microLabMessage(message: string) {
  return message.replace(/(^|[\s(])PCSS(?: MicroLab)?(?=[\s,):!?]|\.(?:\s|$)|$)/g, "$1MicroLab");
}
