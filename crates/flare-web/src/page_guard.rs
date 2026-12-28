//! The page script that keeps the browser's print preview and file system pickers from a web panel's page (rule 1781):
//! the Windows host (`host::native_ui`) and the macOS CEF host (`macos/host.rs`) both add it to every document of the
//! panel's page, and both answer its marked `alert` at once and tell the window (`WebEvent::Withheld`).

use crate::backend::DialogKind;

/// What the page script's `alert` begins with when it asks Flare (`print`, `file` follow): a private-use character no
/// page writes by chance. A page that writes it only asks for what `window.print()` asks anyway.
const ASK_MARK: &str = "\u{E000}flare-ask:";

/// Run in every document before its own scripts: `window.print()` and `execCommand('print')` ask Flare instead of
/// opening the preview, and the file system pickers are refused (each says so to Flare). The page's own `alert` is
/// taken first, so a page that replaces it later cannot stop the ask. A window the page opens is guarded as
/// `window.open` (or `document.open` with three arguments) returns: its first blank document can be written and printed before the browser runs this there.
pub const GUARD_SCRIPT: &str = r#"(function(){
var seen=new WeakSet();
function guard(w){
var D=w.Document;if(seen.has(D))return;seen.add(D);
var al=null;try{al=w.alert.bind(w);}catch(e){}
function ask(k){try{if(al)al('\uE000flare-ask:'+k);}catch(e){}}
try{Object.defineProperty(w,'print',{value:function print(){ask('print');},writable:true,configurable:true});}catch(e){}
['showOpenFilePicker','showSaveFilePicker','showDirectoryPicker'].forEach(function(n){
if(typeof w[n]!=='function')return;
try{Object.defineProperty(w,n,{value:function(){ask('file');return Promise.reject(new DOMException('Flare does not open this file picker','AbortError'));},writable:true,configurable:true});}catch(e){}
});
try{D.prototype.execCommand=new Proxy(D.prototype.execCommand,{apply:function(f,t,a){
if(a.length){a[0]=String(a[0]);if(a[0].toLowerCase()==='print'){ask('print');return true;}}
return Reflect.apply(f,t,a);}});}catch(e){}
[w,D.prototype].forEach(function(h){
try{h.open=new Proxy(h.open,{apply:function(f,t,a){
var o=Reflect.apply(f,t,a);try{if(o)guard(o);}catch(e){}return o;}});}catch(e){}
});
}
try{guard(window);}catch(e){}
})();"#;

/// Run beside it in the pages of a linked computer's browser: a page there writes nothing to this PC's clipboard, also
/// not after a click, since an agent on that computer can click. The person's own Ctrl+C is the browser's and works.
pub const CLIPBOARD_SCRIPT: &str = r#"(function(){
try{var C=window.Clipboard&&window.Clipboard.prototype;
if(C)['write','writeText'].forEach(function(n){Object.defineProperty(C,n,{value:function(){
return Promise.reject(new DOMException('Flare keeps the clipboard from this page','NotAllowedError'));},writable:false,configurable:false});});}catch(e){}
try{var P=Document.prototype,x=P.execCommand;Object.defineProperty(P,'execCommand',{value:function execCommand(){
var a=Array.prototype.slice.call(arguments);
if(a.length){a[0]=String(a[0]);var n=a[0].toLowerCase();if(n==='copy'||n==='cut')return false;}
return Reflect.apply(x,this,a);},writable:false,configurable:false});}catch(e){}
})();"#;

/// What the page script asked Flare for with an `alert` (the host answers it at once): print or a file
/// picker. Any other dialog is the page's.
pub fn ask_of(alert: bool, message: &str) -> Option<DialogKind> {
    match message.strip_prefix(ASK_MARK)? {
        "print" if alert => Some(DialogKind::Print),
        "file" if alert => Some(DialogKind::File),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_scripts_marked_alert_asks_flare() {
        assert_eq!(
            ask_of(true, "\u{E000}flare-ask:print"),
            Some(DialogKind::Print)
        );
        assert_eq!(
            ask_of(true, "\u{E000}flare-ask:file"),
            Some(DialogKind::File)
        );
        assert_eq!(
            ask_of(false, "\u{E000}flare-ask:print"),
            None,
            "a confirm is the page's"
        );
        assert_eq!(ask_of(true, "flare-ask:print"), None);
        assert_eq!(ask_of(true, "\u{E000}flare-ask:print now"), None);
        assert_eq!(ask_of(true, "Saved"), None);
        // The script writes the same marker.
        assert!(GUARD_SCRIPT.contains("'\\uE000flare-ask:'"));
    }
}
