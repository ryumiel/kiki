import json, pathlib, subprocess, sys
root = pathlib.Path(sys.argv[1])
pid, label, js = sys.argv[2:]
template = 'expression -l objc++ -- ^{ for (UIScene *scene in [[UIApplication sharedApplication] connectedScenes]) { if (![scene isKindOfClass:[UIWindowScene class]]) continue; for (UIWindow *window in [(UIWindowScene *)scene windows]) { NSMutableArray *views = [NSMutableArray arrayWithObject:window]; for (NSUInteger i = 0; i < [views count]; i++) { UIView *view = [views objectAtIndex:i]; if ([view isKindOfClass:(Class)NSClassFromString(@"WKWebView")]) { (void)[(id)view evaluateJavaScript:@"document.title=JSON.stringify({visibility:document.visibilityState,hasFocus:document.hasFocus(),ready:document.readyState,documentIdPresent:typeof window.__KIKI_NATIVE_STATE_DOCUMENT_ID__===\'string\',status:document.querySelector(\'[role=status]\')?.textContent})" completionHandler:nil]; } [views addObjectsFromArray:[view subviews]]; } } } }()\nprocess detach\nquit\n'
value = root / "value.lldb"
value.write_text('expression -l objc++ -- ^id { for (UIScene *scene in [[UIApplication sharedApplication] connectedScenes]) { if (![scene isKindOfClass:[UIWindowScene class]]) continue; for (UIWindow *window in [(UIWindowScene *)scene windows]) { NSMutableArray *views = [NSMutableArray arrayWithObject:window]; for (NSUInteger i = 0; i < [views count]; i++) { UIView *view = [views objectAtIndex:i]; if ([view isKindOfClass:(Class)NSClassFromString(@"WKWebView")]) { return (id)[(id)view title]; } [views addObjectsFromArray:[view subviews]]; } } } return nil; }()\nprocess detach\nquit\n')
start = template.index('@"document.title')
end = template.index(' completionHandler:nil]', start)
script = root / 'eval.lldb'
script.write_text(template[:start] + '@' + json.dumps(js, ensure_ascii=False) + template[end:])
for action, path in [('write', script), ('value', value)]:
    with (root / f'{label}-{action}.log').open('w') as out:
        subprocess.run(['xcrun', 'lldb', '-b', '-p', pid, '-s', str(path)], stdout=out, stderr=subprocess.STDOUT, check=True, timeout=20)

with (root / f"{label}-value.log").open() as log:
    for line in log:
        if "(NSString *)" in line or "(__NSCFString *)" in line:
            value = json.loads(line[line.index('"'):].strip())
            (root / f"{label}-title.txt").write_text(value)
            break
