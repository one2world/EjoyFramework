//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections;
using EjoyFramework.Core.UI.Mvvm;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 虚拟化滚动列表 MVVM 绑定器：将 ViewModel 上的 <see cref="IObservableList"/> 或 <see cref="IList"/>
    /// 无缝桥接到 <see cref="RecyclableScrollList"/>，仅实例化可视区域内的少量复用 Cell，
    /// 并自动为每个可视 Cell 注入子级 <see cref="MvvmContext"/>、<see cref="IListItemBinder"/>、<see cref="IRecyclableCell"/> 或子 <see cref="BinderBase"/>。
    /// </summary>
    [RequireComponent(typeof(RecyclableScrollList))]
    [AddComponentMenu("EjoyFramework/Core/UI/MVVM/Recyclable List Binder")]
    public sealed class RecyclableListBinder : BinderBase
    {
        [SerializeField] private RecyclableScrollList m_ScrollList = null;

        private IObservableList m_SubscribedList;
        private IList m_EffectiveList;

        protected override bool SupportsSourceWrites => false;

        protected override Type GetSourceType()
        {
            return typeof(IObservableList);
        }

        private RecyclableScrollList ScrollList
        {
            get
            {
                if (m_ScrollList == null) m_ScrollList = GetComponent<RecyclableScrollList>();
                return m_ScrollList;
            }
        }

        protected override void OnUnbind()
        {
            UnsubscribeList();
            m_EffectiveList = null;
            if (ScrollList != null)
            {
                ScrollList.SetData(null, null);
            }
        }

        protected override void ApplyValue(object value)
        {
            UnsubscribeList();
            m_EffectiveList = null;
            RecyclableScrollList listComponent = ScrollList;
            if (listComponent == null) return;

            if (value is IObservableList obs)
            {
                m_SubscribedList = obs;
                m_SubscribedList.ItemInserted += OnItemInserted;
                m_SubscribedList.ItemRemoved += OnItemRemoved;
                m_SubscribedList.ItemReplaced += OnItemReplaced;
                m_SubscribedList.ItemMoved += OnItemMoved;
                m_SubscribedList.Reset += OnListReset;
                m_EffectiveList = (value as IList) ?? new ObservableListReadOnlyAdapter(obs);
            }
            else if (value is IList rawList)
            {
                m_EffectiveList = rawList;
            }

            if (m_EffectiveList != null)
            {
                listComponent.SetData(m_EffectiveList, BindPooledCell);
            }
            else
            {
                listComponent.SetData(null, null);
            }
        }

        private void OnItemInserted(int index, object item)
        {
            RebuildScrollList();
        }

        private void OnItemRemoved(int index, object item)
        {
            RebuildScrollList();
        }

        private void OnItemMoved(int oldIndex, int newIndex)
        {
            RebuildScrollList();
        }

        private void OnListReset()
        {
            RebuildScrollList();
        }

        private void OnItemReplaced(int index, object oldItem, object newItem)
        {
            RecyclableScrollList listComponent = ScrollList;
            if (listComponent != null)
            {
                listComponent.NotifyDataChanged();
            }
        }

        private void RebuildScrollList()
        {
            RecyclableScrollList listComponent = ScrollList;
            if (listComponent != null && m_EffectiveList != null)
            {
                listComponent.SetData(m_EffectiveList, BindPooledCell);
            }
        }

        private static void BindPooledCell(RecyclableScrollList.RecycleCell cell, int index, object item)
        {
            if (cell.Go == null) return;

            if (cell.Go.TryGetComponent<MvvmContext>(out MvvmContext ctx))
            {
                ctx.DataContext = item as IBindable;
            }
            else if (item is IBindable bindableItem)
            {
                BinderBase[] binders = cell.Go.GetComponentsInChildren<BinderBase>(includeInactive: true);
                for (int i = 0; i < binders.Length; i++)
                {
                    if (binders[i] == null || IsInsideNestedScope(cell.Go.transform, binders[i].transform)) continue;
                    binders[i].Bind(bindableItem);
                }
            }

            IListItemBinder[] itemBinders = cell.Go.GetComponentsInChildren<IListItemBinder>(includeInactive: true);
            for (int i = 0; i < itemBinders.Length; i++)
            {
                if (itemBinders[i] is Component comp && IsInsideNestedScope(cell.Go.transform, comp.transform)) continue;
                itemBinders[i].OnBindListItem(item);
            }

            if (cell.CellComponent is IRecyclableCell rc)
            {
                rc.OnBind(index, item);
            }
        }

        private static bool IsInsideNestedScope(Transform root, Transform node)
        {
            Transform cur = node.parent;
            while (cur != null && cur != root)
            {
                if (cur.TryGetComponent<MvvmContext>(out _) ||
                    cur.TryGetComponent<ListBinder>(out _) ||
                    cur.TryGetComponent<RecyclableListBinder>(out _))
                {
                    return true;
                }
                cur = cur.parent;
            }
            return false;
        }

        private void UnsubscribeList()
        {
            if (m_SubscribedList != null)
            {
                m_SubscribedList.ItemInserted -= OnItemInserted;
                m_SubscribedList.ItemRemoved -= OnItemRemoved;
                m_SubscribedList.ItemReplaced -= OnItemReplaced;
                m_SubscribedList.ItemMoved -= OnItemMoved;
                m_SubscribedList.Reset -= OnListReset;
                m_SubscribedList = null;
            }
        }

        private sealed class ObservableListReadOnlyAdapter : IList
        {
            private readonly IObservableList m_Source;

            public ObservableListReadOnlyAdapter(IObservableList source)
            {
                m_Source = source;
            }

            public object this[int index]
            {
                get { return m_Source.GetItem(index); }
                set { throw new NotSupportedException(); }
            }

            public int Count => m_Source.Count;
            public bool IsReadOnly => true;
            public bool IsFixedSize => false;
            public bool IsSynchronized => false;
            public object SyncRoot => this;

            public int Add(object value) => throw new NotSupportedException();
            public void Clear() => throw new NotSupportedException();
            public bool Contains(object value) => IndexOf(value) >= 0;
            public void CopyTo(Array array, int index)
            {
                for (int i = 0; i < m_Source.Count; i++)
                {
                    array.SetValue(m_Source.GetItem(i), index + i);
                }
            }
            public IEnumerator GetEnumerator()
            {
                for (int i = 0; i < m_Source.Count; i++)
                {
                    yield return m_Source.GetItem(i);
                }
            }
            public int IndexOf(object value)
            {
                for (int i = 0; i < m_Source.Count; i++)
                {
                    if (Equals(m_Source.GetItem(i), value)) return i;
                }
                return -1;
            }
            public void Insert(int index, object value) => throw new NotSupportedException();
            public void Remove(object value) => throw new NotSupportedException();
            public void RemoveAt(int index) => throw new NotSupportedException();
        }
    }
}
