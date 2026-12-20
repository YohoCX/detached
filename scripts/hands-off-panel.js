// Non-activating countdown panel before a run that takes keyboard or mouse focus.
// Ported from shellio (MIT, see LICENSE-shellio.txt in this directory).
//
//   osascript -l JavaScript hands-off-panel.js <seconds> <what>
//
// Prints one line: "start" when the countdown expires, "now" on Start now, or "defer <seconds>".
ObjC.import('Cocoa');

const DEFERS = [[300, 'Defer 5 min'], [600, 'Defer 10 min']];
const WIDTH = 640;
const HEIGHT = 170;
// JXA surfaces $.NSEventMaskAny as a string, which causes nextEventMatchingMask to return nil.
const ANY_EVENT = 0xffffffff;

let choice = null;

ObjC.registerSubclass({
  name: 'HandsOffPanel',
  superclass: 'NSPanel',
  methods: {
    canBecomeKeyWindow: { types: ['bool', []], implementation: () => false },
    canBecomeMainWindow: { types: ['bool', []], implementation: () => false },
  },
});

ObjC.registerSubclass({
  name: 'HandsOffButton',
  superclass: 'NSButton',
  methods: {
    'acceptsFirstMouse:': { types: ['bool', ['id']], implementation: () => true },
  },
});

ObjC.registerSubclass({
  name: 'HandsOffTarget',
  methods: {
    'pick:': {
      types: ['void', ['id']],
      implementation: (sender) => {
        const tag = Number(sender.tag);
        choice = tag === 0 ? 'now' : 'defer ' + tag;
      },
    },
  },
});

function label(text, size, bold, y) {
  const field = $.NSTextField.labelWithString(text);
  field.font = bold ? $.NSFont.boldSystemFontOfSize(size) : $.NSFont.systemFontOfSize(size);
  field.textColor = $.NSColor.blackColor;
  field.frame = $.NSMakeRect(20, y, WIDTH - 40, size + 8);
  return field;
}

function button(title, tag, x, width, target) {
  const b = $.HandsOffButton.alloc.initWithFrame($.NSMakeRect(x, 16, width, 32));
  b.title = title;
  b.bezelStyle = $.NSBezelStyleRounded;
  b.tag = tag;
  b.target = target;
  b.action = 'pick:';
  return b;
}

function run(argv) {
  const seconds = parseInt(argv[0], 10);
  if (!(seconds > 0)) throw new Error('countdown seconds must be a positive integer');
  const what = argv[1] || 'tests';

  const app = $.NSApplication.sharedApplication;
  app.setActivationPolicy($.NSApplicationActivationPolicyAccessory);
  app.finishLaunching;

  const screen = $.NSScreen.mainScreen.visibleFrame;
  const rect = $.NSMakeRect(
    screen.origin.x + (screen.size.width - WIDTH) / 2,
    screen.origin.y + screen.size.height - HEIGHT - 40,
    WIDTH,
    HEIGHT,
  );
  const panel = $.HandsOffPanel.alloc.initWithContentRectStyleMaskBackingDefer(
    rect,
    $.NSWindowStyleMaskTitled | $.NSWindowStyleMaskNonactivatingPanel,
    $.NSBackingStoreBuffered,
    false,
  );
  panel.title = 'Detached tests';
  panel.floatingPanel = true;
  panel.becomesKeyOnlyIfNeeded = true;
  panel.hidesOnDeactivate = false;
  panel.level = $.NSStatusWindowLevel;
  panel.collectionBehavior =
    $.NSWindowCollectionBehaviorCanJoinAllSpaces | $.NSWindowCollectionBehaviorFullScreenAuxiliary;
  panel.opaque = true;
  // Light appearance keeps black text and buttons legible on yellow in dark mode too.
  panel.appearance = $.NSAppearance.appearanceNamed($.NSAppearanceNameAqua);
  panel.titlebarAppearsTransparent = true;
  panel.backgroundColor = $.NSColor.colorWithSRGBRedGreenBlueAlpha(1.0, 0.8, 0.0, 1.0);

  const target = $.HandsOffTarget.alloc.init;
  const view = panel.contentView;
  const title = label('', 20, true, HEIGHT - 50);
  view.addSubview(title);
  view.addSubview(
    label('Do not touch the keyboard or mouse until "desktop is free".', 13, false, HEIGHT - 78),
  );
  view.addSubview(label(what, 11, false, HEIGHT - 100));
  view.addSubview(button(DEFERS[0][1], DEFERS[0][0], 20, 180, target));
  view.addSubview(button(DEFERS[1][1], DEFERS[1][0], 208, 190, target));
  view.addSubview(button('Start now', 0, WIDTH - 200, 180, target));

  panel.orderFrontRegardless;

  const start = Date.now();
  while (choice === null) {
    const left = Math.max(0, Math.ceil(seconds - (Date.now() - start) / 1000));
    title.stringValue = 'Tests starting in ' + left + ' s';
    if (left === 0) {
      choice = 'start';
      break;
    }
    const event = app.nextEventMatchingMaskUntilDateInModeDequeue(
      ANY_EVENT,
      $.NSDate.dateWithTimeIntervalSinceNow(0.1),
      $.NSDefaultRunLoopMode,
      true,
    );
    if (!event.isNil()) app.sendEvent(event);
  }
  panel.orderOut(null);
  return choice;
}
