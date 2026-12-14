// Plico 的 QuickLook 预览：空格看一眼包里有什么。
//
// 只读列表，不解压、不写盘。列目录走 plico_ql_list（plico-ql 静态库），
// 因为扩展在沙盒里，起不了 7zz 这类外部进程。
#import <Cocoa/Cocoa.h>
#import <Quartz/Quartz.h>

extern char *plico_ql_list(const char *path, unsigned int limit);
extern void plico_ql_free(char *text);

static NSString *humanSize(unsigned long long bytes) {
  if (bytes < 1024) return [NSString stringWithFormat:@"%llu B", bytes];
  double value = (double)bytes;
  NSArray *units = @[ @"KB", @"MB", @"GB", @"TB" ];
  NSUInteger unit = 0;
  value /= 1024.0;
  while (value >= 1024.0 && unit + 1 < units.count) {
    value /= 1024.0;
    unit += 1;
  }
  return [NSString stringWithFormat:@"%.1f %@", value, units[unit]];
}

@interface PlicoPreview : NSViewController <QLPreviewingController, NSTableViewDataSource>
@end

@implementation PlicoPreview {
  NSArray<NSDictionary *> *_rows;
  NSTextField *_summary;
  NSTableView *_table;
}

- (void)loadView {
  NSView *root = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 760, 520)];

  _summary = [NSTextField labelWithString:@""];
  _summary.font = [NSFont systemFontOfSize:12];
  _summary.textColor = [NSColor secondaryLabelColor];
  _summary.frame = NSMakeRect(16, 492, 728, 18);
  _summary.autoresizingMask = NSViewWidthSizable | NSViewMinYMargin;
  [root addSubview:_summary];

  NSTableView *table = [[NSTableView alloc] initWithFrame:NSMakeRect(0, 0, 728, 480)];
  table.rowHeight = 21;
  table.usesAlternatingRowBackgroundColors = YES;
  table.gridStyleMask = NSTableViewGridNone;
  table.headerView = [[NSTableHeaderView alloc] init];
  table.allowsColumnResizing = YES;
  table.allowsMultipleSelection = NO;
  table.columnAutoresizingStyle = NSTableViewFirstColumnOnlyAutoresizingStyle;
  table.dataSource = self;

  NSTableColumn *name = [[NSTableColumn alloc] initWithIdentifier:@"name"];
  name.title = @"名称";
  name.width = 600;
  name.minWidth = 160;
  [table addTableColumn:name];

  NSTableColumn *size = [[NSTableColumn alloc] initWithIdentifier:@"size"];
  size.title = @"大小";
  size.width = 96;
  size.minWidth = 70;
  NSTextFieldCell *cell = [[NSTextFieldCell alloc] initTextCell:@""];
  cell.alignment = NSTextAlignmentRight;
  size.dataCell = cell;
  [table addTableColumn:size];

  NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, 760, 486)];
  scroll.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
  scroll.hasVerticalScroller = YES;
  scroll.autohidesScrollers = YES;
  scroll.borderType = NSNoBorder;
  scroll.documentView = table;
  [root addSubview:scroll];
  (void)table;
  _table = table;

  self.view = root;
}

- (NSInteger)numberOfRowsInTableView:(NSTableView *)tableView {
  return (NSInteger)_rows.count;
}

- (id)tableView:(NSTableView *)tableView objectValueForTableColumn:(NSTableColumn *)column row:(NSInteger)row {
  NSDictionary *item = _rows[(NSUInteger)row];
  if ([column.identifier isEqualToString:@"size"]) {
    return [item[@"isDir"] boolValue] ? @"—" : humanSize([item[@"size"] unsignedLongLongValue]);
  }
  return item[@"path"] ?: @"";
}

- (void)preparePreviewOfFileAtURL:(NSURL *)url completionHandler:(void (^)(NSError *))handler {
  NSString *path = url.path;
  dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
    char *json = plico_ql_list(path.fileSystemRepresentation, 0);
    NSString *text = json ? [NSString stringWithUTF8String:json] : nil;
    if (json) plico_ql_free(json);
    NSDictionary *payload = nil;
    if (text.length) {
      NSData *data = [text dataUsingEncoding:NSUTF8StringEncoding];
      payload = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
    }
    dispatch_async(dispatch_get_main_queue(), ^{
      [self apply:payload url:url];
      handler(nil);
    });
  });
}

- (void)apply:(NSDictionary *)payload url:(NSURL *)url {
  NSArray *list = payload[@"list"];
  _rows = [list isKindOfClass:[NSArray class]] ? list : @[];
  [_table reloadData];

  NSString *error = payload[@"error"];
  if ([error isKindOfClass:[NSString class]] && error.length) {
    _summary.stringValue = error;
    return;
  }

  NSMutableArray *parts = [NSMutableArray array];
  NSString *format = payload[@"format"];
  if ([format isKindOfClass:[NSString class]]) [parts addObject:format];
  NSNumber *entries = payload[@"entries"];
  if ([entries isKindOfClass:[NSNumber class]]) {
    [parts addObject:[NSString stringWithFormat:@"%@ 个条目", entries]];
  }
  NSNumber *total = payload[@"totalSize"];
  if ([total isKindOfClass:[NSNumber class]]) {
    [parts addObject:humanSize([total unsignedLongLongValue])];
  }
  BOOL locked = [payload[@"headerEncrypted"] boolValue];
  if (locked) [parts addObject:@"加密头，需密码"];
  else if ([payload[@"encrypted"] boolValue]) [parts addObject:@"含加密条目"];
  if ([payload[@"truncated"] boolValue]) [parts addObject:@"仅列出前 400 条"];

  _summary.stringValue = [NSString stringWithFormat:@"%@ — %@", url.lastPathComponent,
                                                     [parts componentsJoinedByString:@" · "]];
}
@end
