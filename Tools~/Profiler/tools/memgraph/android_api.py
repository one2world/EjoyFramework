"""Local-only workbench entry. Stdin holds a JSON document, never a command."""
import contextlib
import json
from pathlib import Path
import sys
import subprocess
import tempfile

from checkpoints import collect, targets, sample_app
from import_android import archive

def completed(ids):
    if not isinstance(ids,list) or not ids or not all(isinstance(i,str) and i for i in ids):
        raise ValueError("未生成有效报告")
    return {"ok":True,"ids":ids}


def main():
    root=Path(sys.argv[1])
    action=sys.argv[2]
    if action=="targets":
        online=subprocess.check_output(["adb","devices"],timeout=8,text=True).splitlines()
        warnings=[]
        try:
            items=targets(root,online,warnings)
        except (OSError,ValueError):
            items=[]
            warnings.append("Android 设备配置无效")
        import importlib.util
        perfetto=importlib.util.find_spec("android_tools") is not None
        if not perfetto and any("package" in t for t in items):
            warnings.append("本机缺少 Perfetto 适配器 android_tools，普通启动仍可用")
        system_ready=False
        if (root/"sysfirst.json").exists():
            import sysfirst
            try:
                cfg=sysfirst.config(root)
                missing=[]
                for key in ("kit","unity","il2cpp","llvm"):
                    try:
                        sysfirst.path(cfg,key)
                    except (OSError, KeyError):
                        missing.append(key)
                if missing:
                    warnings.append("系统采集缺少本机文件 · "+", ".join(missing))
                else:
                    try:
                        sysfirst.check_kit(cfg)
                        system_ready=True
                    except (OSError,ValueError) as error:
                        warnings.append("系统采集不可用 · "+str(error)[:100])
                if cfg["serial"]+"\tdevice" in online:
                    items.append(dict(sysfirst.target(cfg),system=True))
            except (ValueError,KeyError,OSError,TypeError):
                warnings.append("系统映射采集配置无效")
        from unity_launch import verify_android
        verified=[]
        for item in items:
            if "package" in item:
                try:
                    verify_android(root,item)
                except (subprocess.SubprocessError,OSError,ValueError) as e:
                    warnings.append(item["package"]+" · "+(str(e) if isinstance(e,ValueError) else "未安装或无法核验开发构建"))
                    continue
            verified.append(item)
        serials=[line.split("\t")[0] for line in online if line.endswith("\tdevice")]
        return {"devices":len(serials),"serials":serials,
                "system_ready":system_ready,"perfetto":perfetto,
                "configured":(root/"sysfirst.json").is_file() or (root/"android-devices.json").exists(), "targets":verified,"warnings":warnings}
    if action=="start":
        body=json.loads(sys.stdin.buffer.read())
        if body.get("confirm") is not True:
            raise ValueError("需要明确启动测试")
        if "package" in body["target"]:
            with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(sys.stderr):
                cold=body.get("cold") is True
                seconds=body.get("seconds",25 if cold else 10)
                interval=body.get("interval",65536 if cold else 4096)
                if type(seconds)!=int or not (25 if cold else 5)<=seconds<=120 or type(interval)!=int or not (65536 if cold else 4096)<=interval<=1048576:
                    raise ValueError("采集时长或采样间隔越界")
                ids=sample_app(root,body["target"],Path(tmp),cold=cold,seconds=seconds,interval=interval)
            return completed(ids)
        content=json.dumps(collect(root,body["target"])).encode()
    elif action=="import":
        content=sys.stdin.buffer.read()
    else:
        raise ValueError("unknown operation")
    with tempfile.TemporaryDirectory() as tmp:
        path=Path(tmp)/"record.json"
        path.write_bytes(content)
        with contextlib.redirect_stdout(sys.stderr):
            ids=archive(path,root/"memgraphs",filename=(sys.argv[3] if len(sys.argv)>3 else "") or None,
                    captured=(sys.argv[4] if len(sys.argv)>4 else "") or None)
    return completed(ids)

if __name__=="__main__":
    try:
        print(json.dumps(main()))
    except Exception as e:
        print(json.dumps({"error":str(e)[:250]}))
