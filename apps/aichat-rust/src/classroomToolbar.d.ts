export function mountClassroomToolbar(options: {
  host: HTMLElement;
  right: HTMLElement;
  shadow: ShadowRoot;
  invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown>;
  bluetoothSupported: boolean;
}): (english: boolean) => void;
