//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.IO;
using EjoyFramework.Core.Save;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 基于文件系统的 ISaveStorageHelper：存档放在 Application.persistentDataPath/saves/slot_N.sav
    /// </summary>
    public sealed class FileSaveStorageHelper : ISaveStorageHelper, ISaveBackupStorage
    {
        private const string DirectoryName = "saves";
        private const string FilePrefix = "slot_";
        private const string FileExt = ".sav";
        private const string TmpExt = ".tmp";
        private const string BakExt = ".bak";

        private readonly string m_Root;

        public FileSaveStorageHelper(string rootOverride = null)
        {
            m_Root = string.IsNullOrEmpty(rootOverride)
                ? Path.Combine(Application.persistentDataPath, DirectoryName)
                : rootOverride;
            if (!Directory.Exists(m_Root)) Directory.CreateDirectory(m_Root);
        }

        public bool Exists(int slotId) => File.Exists(GetPath(slotId));
        public byte[] Read(int slotId) => File.ReadAllBytes(GetPath(slotId));

        /// <summary>
        /// 原子写入：先写 &lt;path&gt;.tmp 并 flush 到磁盘，再原子替换正式文件。
        /// 目标已存在时用 File.Replace（同时把旧的有效文件保留为 &lt;path&gt;.bak）；
        /// 不存在时 File.Move。任何失败都清理临时文件，保证正式存档永不被半截写入破坏。
        /// </summary>
        public void Write(int slotId, byte[] payload)
        {
            string path = GetPath(slotId);
            string tmp = path + TmpExt;
            string bak = path + BakExt;
            try
            {
                using (var fs = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None))
                {
                    fs.Write(payload, 0, payload.Length);
                    fs.Flush(true);
                }

                if (File.Exists(path))
                {
                    // 原子替换；上一份有效存档保留为 .bak 供 LoadSlot 回退
                    File.Replace(tmp, path, bak, ignoreMetadataErrors: true);
                }
                else
                {
                    File.Move(tmp, path);
                }
            }
            catch
            {
                if (File.Exists(tmp))
                {
                    try { File.Delete(tmp); } catch { /* 清理失败不掩盖原始异常 */ }
                }
                throw;
            }
        }

        /// <summary>独立清理主文件、备份与临时文件，任一删除失败均返回 Failed。</summary>
        public SaveSlotDeleteResult DeleteSlot(int slotId)
        {
            string path = GetPath(slotId);
            bool hadPrimary = File.Exists(path);
            bool deleted = TryDeleteFile(path);
            bool backupDeleted = TryDeleteFile(path + BakExt);
            bool tempDeleted = TryDeleteFile(path + TmpExt);
            if (!deleted || !backupDeleted || !tempDeleted) return SaveSlotDeleteResult.Failed;
            return hadPrimary ? SaveSlotDeleteResult.Deleted : SaveSlotDeleteResult.NotFound;
        }

        private static bool TryDeleteFile(string path)
        {
            try
            {
                File.Delete(path);
                return true;
            }
            catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException)
            {
                FrameworkLog.Warning("Failed to delete save file '{0}': {1}", path, ex);
                return false;
            }
        }

        [Obsolete("Use DeleteSlot and inspect SaveSlotDeleteResult.")]
        public bool Delete(int slotId) => DeleteSlot(slotId) == SaveSlotDeleteResult.Deleted;

        /// <summary>读取 .bak 备份字节；不存在返回 null（供 SaveManager 在主存档损坏时回退）。</summary>
        public byte[] ReadBackup(int slotId)
        {
            string bak = GetPath(slotId) + BakExt;
            return File.Exists(bak) ? File.ReadAllBytes(bak) : null;
        }

        /// <summary>是否存在 .bak 备份。</summary>
        public bool BackupExists(int slotId) => File.Exists(GetPath(slotId) + BakExt);

        public int[] EnumerateSlotIds()
        {
            if (!Directory.Exists(m_Root)) return Array.Empty<int>();
            var ids = new List<int>();
            foreach (var f in Directory.GetFiles(m_Root, FilePrefix + "*" + FileExt))
            {
                string name = Path.GetFileNameWithoutExtension(f);
                if (name.StartsWith(FilePrefix) && int.TryParse(name.Substring(FilePrefix.Length), out int id))
                {
                    ids.Add(id);
                }
            }
            return ids.ToArray();
        }

        private string GetPath(int slotId) => Path.Combine(m_Root, FilePrefix + slotId + FileExt);
    }
}
