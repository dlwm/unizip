// Provide CF_HDROP so Shell copies the actual extracted files (including their NTFS streams).
#ifdef __clang__
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wpragma-pack"
#pragma clang diagnostic ignored "-Wignored-attributes"
#pragma clang diagnostic ignored "-Wignored-pragma-intrinsic"
#endif
#include <windows.h>
#include <shlobj.h>
#include <sddl.h>
#include <stdint.h>
#ifdef __clang__
#pragma clang diagnostic pop
#endif

extern "C" const wchar_t *unizip_explorer_paths(void *session, size_t *length);
extern "C" void unizip_explorer_release(void *session);

// Install the private ACL at creation, before any archive data can be written.
extern "C" DWORD unizip_create_drag_directory(HANDLE parent, const wchar_t *path)
{
    DWORD flags = 0;
    if (!GetVolumeInformationByHandleW(parent, nullptr, 0, nullptr, nullptr, &flags, nullptr, 0))
        return GetLastError();
    const DWORD required = FILE_PERSISTENT_ACLS | FILE_NAMED_STREAMS;
    if ((flags & required) != required)
        return ERROR_NOT_SUPPORTED;

    PSECURITY_DESCRIPTOR descriptor = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
            L"D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)", SDDL_REVISION_1, &descriptor, nullptr))
        return GetLastError();

    SECURITY_ATTRIBUTES attributes{sizeof(attributes), descriptor, FALSE};
    DWORD result = CreateDirectoryW(path, &attributes) ? ERROR_SUCCESS : GetLastError();
    LocalFree(descriptor);
    return result;
}

namespace
{
// Use COM allocation directly so the shell bridge needs no separate C++ runtime.
struct ComAllocation
{
    static void *operator new(size_t size) noexcept
    {
        return CoTaskMemAlloc(size);
    }
    static void operator delete(void *ptr) noexcept
    {
        CoTaskMemFree(ptr);
    }
};
struct PathRequest
{
    void *session;
    const wchar_t *paths;
    size_t length;
};

DWORD WINAPI prepare(void *arg)
{
    auto *request = static_cast<PathRequest *>(arg);
    request->paths = unizip_explorer_paths(request->session, &request->length);
    return 0;
}

// A consumer can keep the storage medium after Drop returns.
class MediumOwner final : public IUnknown, public ComAllocation
{
    LONG refs = 1;
    IUnknown *source;
    HGLOBAL memory;

  public:
    MediumOwner(IUnknown *source, HGLOBAL memory) : source(source), memory(memory)
    {
        source->AddRef();
    }
    ~MediumOwner()
    {
        GlobalFree(memory);
        source->Release();
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **out) override
    {
        if (!out)
            return E_POINTER;
        *out = nullptr;
        if (iid != IID_IUnknown)
            return E_NOINTERFACE;
        *out = static_cast<IUnknown *>(this);
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override
    {
        return InterlockedIncrement(&refs);
    }
    ULONG STDMETHODCALLTYPE Release() override
    {
        ULONG n = InterlockedDecrement(&refs);
        if (!n)
            delete this;
        return n;
    }
};

class ArchiveData final : public IDataObject, public IDataObjectAsyncCapability, public ComAllocation
{
    LONG refs = 1;
    void *session;
    BOOL asyncMode = TRUE;
    BOOL inOperation = FALSE;
    bool preparing = false;
    HWND sourceWindow;
    bool overSourceWindow() const
    {
        POINT cursor;
        if (!sourceWindow || !GetCursorPos(&cursor))
            return false;
        return GetAncestor(WindowFromPoint(cursor), GA_ROOT) == sourceWindow;
    }
    const CLIPFORMAT preferred = static_cast<CLIPFORMAT>(RegisterClipboardFormatW(L"Preferred DropEffect"));

  public:
    explicit ArchiveData(void *session, HWND window = nullptr) : session(session), sourceWindow(window)
    {
    }
    void finishGesture()
    {
        sourceWindow = nullptr;
    }
    ~ArchiveData()
    {
        unizip_explorer_release(session);
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **out) override
    {
        if (!out)
            return E_POINTER;
        *out = nullptr;
        if (iid == IID_IUnknown || iid == IID_IDataObject)
            *out = static_cast<IDataObject *>(this);
        else if (iid == IID_IDataObjectAsyncCapability)
            *out = static_cast<IDataObjectAsyncCapability *>(this);
        else
            return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override
    {
        return InterlockedIncrement(&refs);
    }
    ULONG STDMETHODCALLTYPE Release() override
    {
        ULONG n = InterlockedDecrement(&refs);
        if (!n)
            delete this;
        return n;
    }
    HRESULT STDMETHODCALLTYPE QueryGetData(FORMATETC *f) override
    {
        if (!f)
            return E_POINTER;
        if (f->cfFormat != CF_HDROP && f->cfFormat != preferred)
            return DV_E_FORMATETC;
        if (f->dwAspect != DVASPECT_CONTENT)
            return DV_E_DVASPECT;
        if (f->lindex != -1)
            return DV_E_LINDEX;
        return (f->tymed & TYMED_HGLOBAL) ? S_OK : DV_E_TYMED;
    }
    HRESULT STDMETHODCALLTYPE GetData(FORMATETC *f, STGMEDIUM *out) override
    {
        if (!out)
            return E_POINTER;
        *out = {};
        HRESULT hr = QueryGetData(f);
        if (FAILED(hr))
            return hr;
        PathRequest request{session, nullptr, 0};
        size_t length = sizeof(DWORD);
        if (f->cfFormat == CF_HDROP)
        {
            // Our own WebView asks for CF_HDROP on DragEnter, before the pointer leaves it.
            if (overSourceWindow())
                return DV_E_FORMATETC;
            if (preparing)
                return E_PENDING;
            HANDLE task = CreateThread(nullptr, 0, prepare, &request, 0, nullptr);
            if (!task)
                return HRESULT_FROM_WIN32(GetLastError());
            preparing = true;
            DWORD index = 0;
            hr = CoWaitForMultipleHandles(COWAIT_DISPATCH_CALLS | COWAIT_DISPATCH_WINDOW_MESSAGES, INFINITE,
                                          1, &task, &index);
            if (FAILED(hr))
                WaitForSingleObject(task, INFINITE);
            CloseHandle(task);
            preparing = false;
            if (FAILED(hr))
                return hr;
            if (!request.paths || request.length > (SIZE_MAX - sizeof(DROPFILES)) / sizeof(wchar_t))
                return E_FAIL;
            length = sizeof(DROPFILES) + request.length * sizeof(wchar_t);
        }
        HGLOBAL memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, length);
        if (!memory)
            return E_OUTOFMEMORY;
        void *data = GlobalLock(memory);
        if (!data)
        {
            GlobalFree(memory);
            return E_OUTOFMEMORY;
        }
        if (f->cfFormat == CF_HDROP)
        {
            auto *header = static_cast<DROPFILES *>(data);
            header->pFiles = sizeof(DROPFILES);
            header->fWide = TRUE;
            CopyMemory(header + 1, request.paths, request.length * sizeof(wchar_t));
        }
        else
        {
            *static_cast<DWORD *>(data) = DROPEFFECT_COPY;
        }
        GlobalUnlock(memory);
        auto *owner = new MediumOwner(static_cast<IDataObject *>(this), memory);
        if (!owner)
        {
            GlobalFree(memory);
            return E_OUTOFMEMORY;
        }
        out->tymed = TYMED_HGLOBAL;
        out->hGlobal = memory;
        out->pUnkForRelease = owner;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE EnumFormatEtc(DWORD direction, IEnumFORMATETC **out) override
    {
        if (direction != DATADIR_GET)
            return E_NOTIMPL;
        FORMATETC formats[] = {{CF_HDROP, nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL},
                               {preferred, nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL}};
        return SHCreateStdEnumFmtEtc(2, formats, out);
    }
    HRESULT STDMETHODCALLTYPE GetCanonicalFormatEtc(FORMATETC *, FORMATETC *out) override
    {
        if (!out)
            return E_POINTER;
        out->ptd = nullptr;
        return E_NOTIMPL;
    }
    HRESULT STDMETHODCALLTYPE GetDataHere(FORMATETC *, STGMEDIUM *) override
    {
        return DATA_E_FORMATETC;
    }
    HRESULT STDMETHODCALLTYPE SetData(FORMATETC *, STGMEDIUM *, BOOL) override
    {
        return E_NOTIMPL;
    }
    HRESULT STDMETHODCALLTYPE DAdvise(FORMATETC *, DWORD, IAdviseSink *, DWORD *) override
    {
        return OLE_E_ADVISENOTSUPPORTED;
    }
    HRESULT STDMETHODCALLTYPE DUnadvise(DWORD) override
    {
        return OLE_E_ADVISENOTSUPPORTED;
    }
    HRESULT STDMETHODCALLTYPE EnumDAdvise(IEnumSTATDATA **) override
    {
        return OLE_E_ADVISENOTSUPPORTED;
    }
    HRESULT STDMETHODCALLTYPE SetAsyncMode(BOOL value) override
    {
        asyncMode = value;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetAsyncMode(BOOL *value) override
    {
        if (!value)
            return E_POINTER;
        *value = asyncMode;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE StartOperation(IBindCtx *) override
    {
        if (!inOperation)
        {
            AddRef();
            inOperation = TRUE;
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE InOperation(BOOL *value) override
    {
        if (!value)
            return E_POINTER;
        *value = inOperation;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE EndOperation(HRESULT, IBindCtx *, DWORD) override
    {
        if (inOperation)
        {
            inOperation = FALSE;
            Release();
        }
        return S_OK;
    }
};
} // namespace

extern "C" HRESULT unizip_explorer_drag(HWND window, void *session)
{
    auto *data = new ArchiveData(session, GetAncestor(window, GA_ROOT));
    if (!data)
    {
        unizip_explorer_release(session);
        return E_OUTOFMEMORY;
    }
    HRESULT hr = S_FALSE;
    if (GetAsyncKeyState(VK_LBUTTON) & 0x8000)
    {
        DWORD effect = DROPEFFECT_NONE;
        hr = SHDoDragDrop(window, data, nullptr, DROPEFFECT_COPY, &effect);
        if (SUCCEEDED(hr))
            hr = effect == DROPEFFECT_COPY ? S_OK : S_FALSE;
    }
    data->finishGesture();
    data->Release();
    return hr;
}
