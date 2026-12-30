//! Per-login advisory locks shared by CLI, REPL and local Web workers.
//! Never unlink a lock file: a second opener must always lock the same inode.
use crate::{discover_usb_unity_targets,TargetEndpoint,UsbPlatform,UsbUnityTarget};
use anyhow::{bail,ensure,Context,Result};
use std::{fs::{File,OpenOptions,TryLockError},io::{Read,Write}};

#[derive(Debug)]
#[must_use]
pub struct DeviceLock { _file:File }

impl Drop for DeviceLock {
 fn drop(&mut self) {
  // A concurrent spawn may still hold a duplicate descriptor until exec.
  // Release the advisory lock at lease end, not at the last inherited close.
  let _ = self._file.unlock();
 }
}

impl DeviceLock {
 pub fn acquire(device:&str,app:&str,kind:&str,job:Option<&str>)->Result<Self>{
  let (platform,id)=device.split_once(':').context("缺少设备身份")?;
  ensure!(!id.is_empty() && id.trim()==id && !id.chars().any(char::is_control),"无效设备身份");
  let key=match platform{
   "ios"=>format!("ios:{}",id.to_ascii_lowercase()),
   "android"=>device.to_owned(),
   "macos" if id=="local"=>device.to_owned(),
   "tcp"=>format!("tcp:{}",id.parse::<std::net::IpAddr>()?.to_canonical()),
   _=>bail!("未知设备平台"),
  };
  let root=std::env::home_dir().context("无法确定用户锁目录")?.join(".unity-profiler-locks");
  let mut dir=std::fs::DirBuilder::new();
  #[cfg(unix)] {use std::os::unix::fs::DirBuilderExt;dir.mode(0o700);}
  if let Err(e)=dir.create(&root){if e.kind()!=std::io::ErrorKind::AlreadyExists{return Err(e.into())}}
  ensure!(root.symlink_metadata()?.is_dir(),"设备锁目录无效");
  let name:String=key.bytes().map(|b|format!("{b:02x}")).collect();
  let path=root.join(name);
  if let Ok(meta)=path.symlink_metadata(){ensure!(meta.is_file(),"设备锁文件无效");}
  let mut opts=OpenOptions::new();
  #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600);}
  let mut file=opts.read(true).write(true).create(true).truncate(false).open(path)?;
  match file.try_lock(){
   Ok(())=>(),
   Err(TryLockError::WouldBlock)=>{
    let mut owner=String::new();
    let _=(&file).take(2048).read_to_string(&mut owner);
    bail!("{device} 已被其他任务占用 {owner}");
   }
   Err(TryLockError::Error(e))=>return Err(e.into()),
  }
  file.set_len(0)?;
  write!(file,"{}",serde_json::json!({"pid":std::process::id(),"kind":kind,"app":app,"job":job}))?;
  Ok(Self{_file:file})
 }
}

pub fn identity(endpoint:&TargetEndpoint)->Result<(String,String)>{
 match endpoint {
  TargetEndpoint::IosUsb{udid:Some(id),..}=>Ok((format!("ios:{}",id.to_ascii_lowercase()),"USB · 前台 App 未核实".into())),
  TargetEndpoint::AndroidUsb{serial:Some(id),package_or_socket:Some(app)} if !app.is_empty()=>Ok((format!("android:{id}"),app.strip_prefix("Unity-").unwrap_or(app).into())),
  TargetEndpoint::Tcp(addr)=>Ok((format!("tcp:{}",addr.ip().to_canonical()),addr.to_string())),
  _=>bail!("请选择明确目标"),
 }
}

fn unique_usb(request:&TargetEndpoint,targets:Vec<UsbUnityTarget>)->Result<TargetEndpoint>{
 let mut matches=targets.into_iter().filter(|t|{
  let serial=match request{
   TargetEndpoint::UsbAuto{serial}=>serial,
   TargetEndpoint::AndroidUsb{serial,package_or_socket} if t.platform==UsbPlatform::AndroidAdb=>{
    if package_or_socket.as_ref().is_some_and(|p|p!=&t.package_or_socket && format!("Unity-{p}")!=t.package_or_socket){return false}
    serial
   }
   TargetEndpoint::IosUsb{udid,..} if t.platform==UsbPlatform::IosIproxy=>udid,
   _=>return false
  };
  serial.as_ref().is_none_or(|s| match t.platform {
   UsbPlatform::IosIproxy => s.eq_ignore_ascii_case(&t.device_serial),
   UsbPlatform::AndroidAdb => s==&t.device_serial,
  })
 });
 let t=matches.next().context("未找到指定 USB Player")?;
 ensure!(matches.next().is_none(),"存在多个 USB Player，请明确指定设备和 App");
 Ok(match t.platform{
  UsbPlatform::AndroidAdb=>TargetEndpoint::AndroidUsb{serial:Some(t.device_serial),package_or_socket:Some(t.package_or_socket)},
  UsbPlatform::IosIproxy=>TargetEndpoint::IosUsb{udid:Some(t.device_serial),remote_port:None}
 })
}

pub fn claim_capture(endpoint:TargetEndpoint,kind:&str)->Result<(TargetEndpoint,DeviceLock)>{
 let endpoint=if identity(&endpoint).is_ok(){endpoint}else{unique_usb(&endpoint,discover_usb_unity_targets())?};
 let (device,app)=identity(&endpoint)?;
 eprintln!("目标 {device} · {app}。USB 与网络身份无法互认时不能保证跨连接互斥，外部工具不受此锁约束。");
 let lock=DeviceLock::acquire(&device,&app,kind,None)?;
 Ok((endpoint,lock))
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]
 fn unique_or_fail(){
  let t=UsbUnityTarget{platform:UsbPlatform::AndroidAdb,device_serial:"d".into(),device_model:"same".into(),package_or_socket:"Unity-p".into(),remote_port:None};
  let auto=TargetEndpoint::UsbAuto{serial:None};
  assert!(unique_usb(&auto,vec![t.clone(),t.clone()]).is_err());
  assert!(unique_usb(&auto,vec![]).is_err());
  assert_eq!(identity(&unique_usb(&auto,vec![t]).unwrap()).unwrap(),("android:d".into(),"p".into()));
 }
}
