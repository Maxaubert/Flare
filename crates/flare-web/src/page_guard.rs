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

/// Run beside it in the pages of a linked computer's browser, where an agent on that computer can click. A page there
/// writes nothing to this PC's clipboard, shows no page or video in a window of its own over the others (it could look
/// like one of Windows') and opens no share window of Windows', also not after a click. The person's own Ctrl+C is the
/// browser's and works.
///
/// It is the second wall. The browser itself has those windows turned off (`hostproxy::browser_arguments`) and denies
/// the clipboard's functions (`host::hold_clipboard`), in every document, whoever calls. Only `execCommand('copy')` has
/// no such wall: the browser asks nobody. So the page's `copy` event is stopped too when a script is behind it. A
/// microtask runs between two listeners only when no script waits below them, as with the person's own Ctrl+C, and a
/// page cannot change that.
///
/// A new window is guarded as it is returned, for the reason above. The page is not trusted: what this calls later was
/// taken before the page could replace it. What it sets stays writable, since [`GUARD_SCRIPT`] wraps it for print; a
/// page that writes there only loses its own way in.
///
/// Left open: a page can take the browser's own functions from a frame in a new window that Flare has not got yet. With
/// that frame's `execCommand` and its `write` (or `open`) it writes its document anew past this script, which drops the
/// listeners, and copies after a click. Nothing that was tried outside the page stops it (measured on WebView2 159: the
/// denial and a policy header do not count for this command, and a page that is held back until the window is Flare's
/// still gets that frame).
#[cfg(windows)] // the browsers of a linked computer are only there so far
pub const REMOTE_SCRIPT: &str = r#"(function(){
var call=Reflect.apply,def=Object.defineProperty,str=String,low=str.prototype.toLowerCase;
var P=Promise,no=P.reject,E=DOMException,S=new WeakSet(),has=S.has,add=S.add,none=Object.create(null);
function put(o,n,f){try{def(o,n,{__proto__:none,value:f,writable:true,configurable:true});}catch(e){}}
function refuse(){return call(no,P,[new E('Flare does not allow this in a page of a linked computer','NotAllowedError')]);}
var on=EventTarget.prototype.addEventListener,stop=Event.prototype.stopImmediatePropagation,hold=Event.prototype.preventDefault;
var soon=queueMicrotask,view=Object.getOwnPropertyDescriptor(Document.prototype,'defaultView').get,bare=true;
function free(){bare=true;}
function first(){bare=false;soon(free);}
function second(e){if(e.isTrusted&&!bare){call(stop,e,[]);call(hold,e,[]);}}
function watch(w){call(on,w,['copy',first,true]);call(on,w,['copy',second,true]);call(on,w,['cut',first,true]);call(on,w,['cut',second,true]);}
// A document that is written anew loses its listeners. `write` opens one that is done by itself and runs what it writes
// at once, so an empty write comes first: it opens the document or not, just as the page's own would.
function again(d){try{var w=call(view,d,[]);if(w)watch(w);}catch(e){}}
function anew(h,n,empty){var f=h[n];put(h,n,function(){
if(empty){call(empty,this,[]);again(this);}
var o=call(f,this,arguments);again(this);return o;});}
var leave=document.exitPictureInPicture;
function wrap(h){var f=h.open;put(h,'open',function open(){
var o=call(f,this,arguments);try{if(o)guard(o);}catch(e){}return o;});}
function guard(w){
var D=w.Document;if(call(has,S,[D]))return;call(add,S,[D]);D=D.prototype;
var C=w.Clipboard;if(C){put(C.prototype,'write',refuse);put(C.prototype,'writeText',refuse);}
var V=w.HTMLVideoElement;if(V)put(V.prototype,'requestPictureInPicture',refuse);
var X=w.DocumentPictureInPicture;if(X)put(X.prototype,'requestWindow',refuse);
var N=w.Navigator;if(N&&'share' in N.prototype)put(N.prototype,'share',refuse);
var x=D.execCommand;put(D,'execCommand',function execCommand(){
if(arguments.length){var n=arguments[0]=str(arguments[0]);n=call(low,n,[]);if(n==='copy'||n==='cut')return false;}
return call(x,this,arguments);});
var W=D.write;wrap(w);wrap(D);anew(D,'open');anew(D,'write',W);anew(D,'writeln',W);watch(w);
}
try{guard(window);}catch(e){}
// The player's own menu has it too.
addEventListener('enterpictureinpicture',function(){call(leave,document,[]);},true);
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
