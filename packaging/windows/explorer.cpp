// A single packaged command supplies the icon and the children of the UniZip menu.
#include <windows.h>
#include <shobjidl.h>
#include <shlwapi.h>
#include <memory>
#include <string>
#include <vector>
#include <new>

struct Action {
    CLSID id;
    PCWSTR flag;
};

static const Action menu = {
    {0x29dff345,0xb98c,0x4728,{0xb9,0xc4,0x46,0xe2,0x33,0x1b,0xf8,0x11}}, nullptr
};
static const Action actions[] = {
    {{0x29dff344,0xb98c,0x4728,{0xb9,0xc4,0x46,0xe2,0x33,0x1b,0xf8,0x11}}, L"--create-from-selection "},
    {{0x29dff341,0xb98c,0x4728,{0xb9,0xc4,0x46,0xe2,0x33,0x1b,0xf8,0x11}}, L""},
    {{0x29dff342,0xb98c,0x4728,{0xb9,0xc4,0x46,0xe2,0x33,0x1b,0xf8,0x11}}, L"--extract-here "},
    {{0x29dff343,0xb98c,0x4728,{0xb9,0xc4,0x46,0xe2,0x33,0x1b,0xf8,0x11}}, L"--extract-to "},
};

struct MenuLabels {
    PCWSTR language;
    PCWSTR titles[ARRAYSIZE(actions)];
};

static bool startsWithLanguage(PCWSTR tag, PCWSTR language) {
    const auto length = wcslen(language);
    return !_wcsnicmp(tag, language, length) &&
        (tag[length] == L'-' || tag[length] == L'\0');
}

static const MenuLabels& menuLabels() {
    static const MenuLabels labels[] = {
#include "explorer-locales.inc"
    };
    static const MenuLabels& selected = []() -> const MenuLabels& {
        wchar_t buffer[1024] = {};
        ULONG count = 0;
        ULONG length = ARRAYSIZE(buffer);
        if (GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &count, buffer, &length)) {
            for (auto tag = buffer; *tag; tag += wcslen(tag) + 1) {
                PCWSTR code = tag;
                if (startsWithLanguage(tag, L"zh")) {
                    const bool traditional = startsWithLanguage(tag, L"zh-Hant") ||
                        startsWithLanguage(tag, L"zh-TW") ||
                        startsWithLanguage(tag, L"zh-HK") ||
                        startsWithLanguage(tag, L"zh-MO");
                    code = traditional ? L"zh-TW" : L"zh-CN";
                }
                for (const auto& locale : labels) {
                    if (startsWithLanguage(code, locale.language)) return locale;
                }
            }
        }
        for (const auto& locale : labels) {
            if (!_wcsicmp(locale.language, L"en")) return locale;
        }
        return labels[0];
    }();
    return selected;
}

static HMODULE module;
static LONG active;
static HRESULT applicationPath(std::wstring& path) {
    std::vector<wchar_t> buffer(32768);
    DWORD n = GetModuleFileNameW(module, buffer.data(), static_cast<DWORD>(buffer.size()));
    if (!n || n >= buffer.size()) return E_FAIL;
    path.assign(buffer.data(), n);
    auto slash = path.find_last_of(L'\\');
    if (slash == std::wstring::npos) return E_FAIL;
    path.replace(slash + 1, std::wstring::npos, L"unizip.exe");
    return S_OK;
}
BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, void*) {
    if (reason == DLL_PROCESS_ATTACH) module = instance;
    return TRUE;
}

template<class Interface> class Object : public Interface {
    LONG refs = 1;
protected:
    Object() { InterlockedIncrement(&active); }
    virtual ~Object() { InterlockedDecrement(&active); }
public:
    ULONG STDMETHODCALLTYPE AddRef() override { return InterlockedIncrement(&refs); }
    ULONG STDMETHODCALLTYPE Release() override {
        ULONG count = InterlockedDecrement(&refs);
        if (!count) delete this;
        return count;
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (iid != IID_IUnknown && iid != __uuidof(Interface)) return E_NOINTERFACE;
        *out = static_cast<Interface*>(this);
        AddRef();
        return S_OK;
    }
};

enum class Selection { Unsupported, Sources, Archives };

// Numbered suffixes also belong to unrelated documents. Offer archive verbs for
// known compound names or a plausible sibling; the worker verifies the actual format.
static bool splitArchiveName(PCWSTR path, PCWSTR ext) {
    if (!ext || *ext != L'.') return false;
    const bool zipped = ext[1] == L'z' || ext[1] == L'Z';
    const wchar_t* digits = ext + (zipped ? 2 : 1);
    const size_t width = wcslen(digits);
    if (zipped ? (width < 2 || width > 3 || (width == 3 && *digits == L'0')) : width != 3) return false;
    unsigned index = 0;
    for (auto p = digits; *p; ++p) {
        if (*p < L'0' || *p > L'9') return false;
        index = index * 10 + (*p - L'0');
    }
    if (!index || index > (zipped ? 127u : 128u)) return false;
    std::wstring stem(path, ext);
    if (!zipped) {
        const auto format = PathFindExtensionW(stem.c_str());
        if (!_wcsicmp(format, L".zip") || !_wcsicmp(format, L".zipx") || !_wcsicmp(format, L".7z")) return true;
    }
    stem += zipped ? L".zip" : (index == 1 ? L".002" : L".001");
    auto attributes = GetFileAttributesW(stem.c_str());
    return attributes != INVALID_FILE_ATTRIBUTES && !(attributes & FILE_ATTRIBUTE_DIRECTORY);
}

static Selection selectionKind(IShellItemArray* items) {
    static const PCWSTR extensions[] = {
#include "archive_extensions.inc"
    };
    DWORD count = 0;
    if (!items || FAILED(items->GetCount(&count)) || !count) return Selection::Unsupported;
    bool archives = count <= 64 * 128; // Apply the archive limit after grouping volumes.
    for (DWORD i = 0; i < count; ++i) {
        IShellItem* item = nullptr;
        if (FAILED(items->GetItemAt(i, &item))) return Selection::Unsupported;
        PWSTR path = nullptr;
        HRESULT hr = item->GetDisplayName(SIGDN_FILESYSPATH, &path);
        item->Release();
        std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> owned(path, CoTaskMemFree);
        if (FAILED(hr) || !path || PathIsRootW(path)) return Selection::Unsupported;
        if (!archives) continue;
        auto ext = PathFindExtensionW(path);
        bool matched = false;
        for (auto candidate : extensions) {
            if (!_wcsicmp(ext, candidate)) { matched = true; break; }
        }
        if (!matched && !splitArchiveName(path, ext)) { archives = false; continue; }
        DWORD attributes = GetFileAttributesW(path);
        if (attributes == INVALID_FILE_ATTRIBUTES || (attributes & FILE_ATTRIBUTE_DIRECTORY)) archives = false;
    }
    return archives ? Selection::Archives : Selection::Sources;
}

static bool visible(const Action& action, Selection selection) {
    return selection != Selection::Unsupported &&
           (&action == &menu || &action == &actions[0] || selection == Selection::Archives);
}

class Command final : public Object<IExplorerCommand> {
    const Action& action;
    bool sourcesOnly = false;
public:
    explicit Command(const Action& action) : action(action) {}
    HRESULT STDMETHODCALLTYPE GetTitle(IShellItemArray*, PWSTR* title) override {
        return SHStrDupW(&action == &menu ? L"UniZip" : menuLabels().titles[&action - actions], title);
    }
    HRESULT STDMETHODCALLTYPE GetIcon(IShellItemArray*, PWSTR* icon) override try {
        if (!icon) return E_POINTER;
        *icon = nullptr;
        std::wstring exe;
        HRESULT hr = applicationPath(exe);
        if (FAILED(hr)) return hr;
        return SHStrDupW((L"\"" + exe + L"\",0").c_str(), icon);
    } catch (...) { return E_OUTOFMEMORY; }
    HRESULT STDMETHODCALLTYPE GetToolTip(IShellItemArray*, PWSTR* tip) override {
        *tip = nullptr;
        return E_NOTIMPL;
    }
    HRESULT STDMETHODCALLTYPE GetCanonicalName(GUID* id) override { *id = action.id; return S_OK; }
    HRESULT STDMETHODCALLTYPE GetState(IShellItemArray* items, BOOL, EXPCMDSTATE* state) override {
        if (!state) return E_POINTER;
        const auto selection = selectionKind(items);
        if (&action == &menu && items) sourcesOnly = selection == Selection::Sources;
        *state = visible(action, selection) ? ECS_ENABLED : ECS_HIDDEN;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Invoke(IShellItemArray* items, IBindCtx*) override try {
        if (&action == &menu) return E_NOTIMPL;
        if (!visible(action, selectionKind(items))) return E_INVALIDARG;
        DWORD count = 0;
        HRESULT counted = items->GetCount(&count);
        if (FAILED(counted)) return counted;
        std::wstring args = action.flag;
        for (DWORD i = 0; i < count; ++i) {
            IShellItem* item = nullptr;
            HRESULT hr = items->GetItemAt(i, &item);
            if (FAILED(hr)) return hr;
            PWSTR path = nullptr;
            hr = item->GetDisplayName(SIGDN_FILESYSPATH, &path);
            item->Release();
            if (FAILED(hr)) return hr;
            std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> owned(path, CoTaskMemFree);
            if (wcschr(path, L'"')) return E_INVALIDARG;
            args += L"\"";
            args += path;
            args += L"\" ";
            if (args.size() > 32766) return HRESULT_FROM_WIN32(ERROR_FILENAME_EXCED_RANGE);
        }
        std::wstring exe;
        HRESULT hr = applicationPath(exe);
        if (FAILED(hr)) return hr;
        SHELLEXECUTEINFOW info = {sizeof(info)};
        info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        info.lpVerb = L"open";
        info.lpFile = exe.c_str();
        info.lpParameters = args.c_str();
        info.nShow = SW_SHOWNORMAL;
        return ShellExecuteExW(&info) ? S_OK : HRESULT_FROM_WIN32(GetLastError());
    } catch (...) { return E_OUTOFMEMORY; }
    HRESULT STDMETHODCALLTYPE GetFlags(EXPCMDFLAGS* flags) override { *flags = &action == &menu ? ECF_HASSUBCOMMANDS : ECF_DEFAULT; return S_OK; }
    HRESULT STDMETHODCALLTYPE EnumSubCommands(IEnumExplorerCommand** out) override;
};

class Children final : public Object<IEnumExplorerCommand> {
    ULONG position;
    const ULONG count;
public:
    Children(ULONG start, ULONG count) : position(start), count(count) {}
    HRESULT STDMETHODCALLTYPE Next(ULONG requested, IExplorerCommand** out, ULONG* fetched) override {
        if (fetched) *fetched = 0;
        if (!out || (!fetched && requested != 1)) return E_POINTER;
        ULONG produced = 0;
        while (produced < requested && position < count) {
            auto child = new(std::nothrow) Command(actions[position]);
            if (!child) {
                for (ULONG i = 0; i < produced; ++i) out[i]->Release();
                position -= produced;
                return E_OUTOFMEMORY;
            }
            out[produced++] = child;
            ++position;
        }
        if (fetched) *fetched = produced;
        return produced == requested ? S_OK : S_FALSE;
    }
    HRESULT STDMETHODCALLTYPE Skip(ULONG n) override {
        ULONG remaining = count - position;
        position += n < remaining ? n : remaining;
        return n <= remaining ? S_OK : S_FALSE;
    }
    HRESULT STDMETHODCALLTYPE Reset() override { position = 0; return S_OK; }
    HRESULT STDMETHODCALLTYPE Clone(IEnumExplorerCommand** out) override {
        if (!out) return E_POINTER;
        *out = new(std::nothrow) Children(position, count);
        return *out ? S_OK : E_OUTOFMEMORY;
    }
};

HRESULT Command::EnumSubCommands(IEnumExplorerCommand** out) {
    if (!out) return E_POINTER;
    *out = nullptr;
    if (&action != &menu) return E_NOTIMPL;
    *out = new(std::nothrow) Children(0, sourcesOnly ? 1 : ARRAYSIZE(actions));
    return *out ? S_OK : E_OUTOFMEMORY;
}

class Factory final : public Object<IClassFactory> {
    const Action& action;
public:
    explicit Factory(const Action& action) : action(action) {}
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer, REFIID iid, void** out) override {
        *out = nullptr;
        if (outer) return CLASS_E_NOAGGREGATION;
        auto command = new(std::nothrow) Command(action);
        if (!command) return E_OUTOFMEMORY;
        HRESULT hr = command->QueryInterface(iid, out);
        command->Release();
        return hr;
    }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL lock) override {
        if (lock) InterlockedIncrement(&active); else InterlockedDecrement(&active);
        return S_OK;
    }
};

extern "C" __declspec(dllexport) HRESULT WINAPI DllCanUnloadNow() { return active ? S_FALSE : S_OK; }
extern "C" __declspec(dllexport) HRESULT WINAPI DllGetClassObject(REFCLSID clsid, REFIID iid, void** out) {
    *out = nullptr;
    // The previous signed manifest can stay registered until the user enables the new package.
    const Action* selected = clsid == menu.id ? &menu : nullptr;
    for (const auto& action : actions) {
        if (clsid == action.id) selected = &action;
    }
    if (selected) {
        auto factory = new(std::nothrow) Factory(*selected);
        if (!factory) return E_OUTOFMEMORY;
        HRESULT hr = factory->QueryInterface(iid, out);
        factory->Release();
        return hr;
    }
    return CLASS_E_CLASSNOTAVAILABLE;
}
