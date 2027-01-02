// Included from Guard.cpp, inside its anonymous namespace. The serialized
// view never leaves the pipes of the reviewing client and this helper.
constexpr size_t MaxView = 4 * 1024 * 1024;
constexpr size_t MaxRules = 16384;
struct FilterMemory {
    void operator()(FWPM_FILTER0* f) const noexcept {
        FwpmFreeMemory0(reinterpret_cast<void**>(&f));
    }
};
using ImageRule = std::pair<bool, std::wstring>; // true = name, false = exact NT AppID
using Selected = std::set<ImageRule>;
void RequireShape(bool ok) {
    if (!ok) throw std::invalid_argument("Incomplete or unexpected persistent filters");
}
bool IsLocalName(const std::wstring& name) {
    return name.size() > 4 && name.size() < 260 &&
        name.find_first_of(L"\\/:") == std::wstring::npos &&
        _wcsicmp(name.c_str() + name.size() - 4, L".exe") == 0;
}
std::wstring UnpackIdentity(const FWP_BYTE_BLOB* blob, bool name) {
    RequireShape(blob && blob->data && blob->size >= 4 &&
                 blob->size <= 65536 && blob->size % sizeof(wchar_t) == 0);
    std::wstring value(blob->size / sizeof(wchar_t), L'\0');
    memcpy(value.data(), blob->data, blob->size);
    RequireShape(value.back() == L'\0');
    value.pop_back();
    RequireShape(value.find(L'\0') == std::wstring::npos && value.front() == L'\\');
    if (name) RequireShape(IsLocalName(value.substr(1)));
    else RequireShape(value.size() > 8 && value.find(L'\\', 1) != std::wstring::npos);
    return value;
}
struct GuardView {
    // Each id/key pair is part of the revision: even removal followed by
    // recreation of identical rules invalidates a previous confirmation.
    std::string wire = "NFGL1";
    std::map<ImageRule, std::array<UINT32, 4>> groups;
    std::vector<UINT64> ids;
    bool dynamic = false;
    template<class T> void Append(const T& value) {
        wire.append(reinterpret_cast<const char*>(&value), sizeof(T));
    }
    void Add(const FWPM_FILTER0& f) {
        RequireShape(IsEqualGUID(f.subLayerKey, SubLayer));
        if ((f.flags & FWPM_FILTER_FLAG_PERSISTENT) == 0) {
            dynamic = true;
            return;
        }
        RequireShape(f.action.type == FWP_ACTION_BLOCK &&
            !(f.flags & (FWPM_FILTER_FLAG_DISABLED | FWPM_FILTER_FLAG_BOOTTIME)) &&
            f.weight.type == FWP_UINT8 && f.weight.uint8 == 4 &&
            f.numFilterConditions == 1 && f.filterCondition && ids.size() < MaxRules &&
            f.filterId && (ids.empty() || f.filterId > ids.back()));
        const auto layer = std::find_if(Layers.begin(), Layers.end(),
            [&](const GUID& key) { return IsEqualGUID(key, f.layerKey); });
        RequireShape(layer != Layers.end());
        const auto& c = f.filterCondition[0];
        RequireShape(IsEqualGUID(c.fieldKey, FWPM_CONDITION_ALE_APP_ID) &&
            c.conditionValue.type == FWP_BYTE_BLOB_TYPE &&
            (c.matchType == FWP_MATCH_PREFIX || c.matchType == FWP_MATCH_EQUAL));
        const auto value = c.conditionValue.byteBlob;
        bool name = c.matchType == FWP_MATCH_PREFIX;
        auto id = UnpackIdentity(value, name);
        UINT8 index = static_cast<UINT8>(layer - Layers.begin());
        ++groups[{name, id}][index];
        ids.push_back(f.filterId);
        Append(f.filterId);
        Append(f.filterKey);
        Append(index);
        Append(static_cast<UINT8>(name));
        Append(value->size);
        wire.append(reinterpret_cast<const char*>(value->data), value->size);
        RequireShape(wire.size() <= MaxView);
    }
    void Validate() const {
        bool named = false;
        for (const auto& [identity, counts] : groups) {
            named |= identity.first;
            for (auto amount : counts) RequireShape(amount && amount == counts[0]);
        }
        RequireShape(named || ids.empty());
    }
    void CheckExpansion(const Selected& proposed) const {
        Validate();
        for (const auto& [identity, _] : groups) {
            // Previous exact AppIDs may belong to a helper that has exited or
            // moved. Never re-resolve or remove these on reconnect.
            if (identity.first && !proposed.contains(identity))
                throw std::invalid_argument("Review held applications before changing selection");
        }
    }
    bool CanRelease(const std::string& expected) const {
        Validate();
        return !dynamic && !ids.empty() && expected == wire;
    }
};
GuardView ReadSelection(HANDLE handle) {
    auto ids = ExistingRules(handle);
    std::sort(ids.begin(), ids.end());
    GuardView result;
    for (auto id : ids) {
        FWPM_FILTER0* value = nullptr;
        Check(FwpmFilterGetById0(handle, id, &value));
        std::unique_ptr<FWPM_FILTER0, FilterMemory> owned(value);
        RequireShape(value && value->filterId == id);
        result.Add(*value);
    }
    result.Validate();
    return result;
}
#ifndef NF_GUARD_FIXTURE
void Snapshot() {
    Engine engine;
    Transaction txn(engine.handle, FWPM_TXN_READ_ONLY);
    const auto view = ReadSelection(engine.handle);
    txn.Commit();
    if (_setmode(_fileno(stdout), _O_BINARY) < 0 ||
        !std::cout.write(view.wire.data(), view.wire.size()).flush())
        throw std::runtime_error("Cannot report filters");
}
void ReleaseReviewed() {
    if (_setmode(_fileno(stdin), _O_BINARY) < 0) throw std::runtime_error("No review");
    std::string expected(MaxView + 1, '\0');
    std::cin.read(expected.data(), expected.size());
    RequireShape(std::cin.eof() && !std::cin.bad() && std::cin.gcount() <= MaxView);
    expected.resize(static_cast<size_t>(std::cin.gcount()));
    // Do not wait on I/O while holding a WFP transaction.
    Engine engine;
    Transaction txn(engine.handle);
    const auto view = ReadSelection(engine.handle);
    RequireShape(view.CanRelease(expected));
    for (auto id : view.ids) Check(FwpmFilterDeleteById0(engine.handle, id));
    Check(FwpmSubLayerDeleteByKey0(engine.handle, &SubLayer));
    txn.Commit();
}
#endif
Selected Proposed(int argc, wchar_t** argv) {
    Selected next;
    for (int i = 5; i < argc; ++i) {
        std::wstring value = argv[i];
        if (value == L"--path") {
            if (++i >= argc) throw std::invalid_argument("Missing image path");
            std::wstring path = argv[i];
            RequireShape(path.size() >= 7 && path[1] == L':' && path[2] == L'\\');
            FWP_BYTE_BLOB* blob = nullptr;
            Check(FwpmGetAppIdFromFileName0(path.c_str(), &blob));
            try {
                next.emplace(false, UnpackIdentity(blob, false));
            } catch (...) {
                FwpmFreeMemory0(reinterpret_cast<void**>(&blob));
                throw;
            }
            FwpmFreeMemory0(reinterpret_cast<void**>(&blob));
        } else {
            RequireShape(IsLocalName(value));
            for (auto& ch : value) ch = static_cast<wchar_t>(std::towlower(ch));
            next.emplace(true, L"\\" + value);
        }
    }
    RequireShape(std::any_of(next.begin(), next.end(), [](const auto& term) { return term.first; }));
    return next;
}
void Extend(Engine& engine, const Selected& next) {
    MakeSubLayer(engine.handle);
    const auto view = ReadSelection(engine.handle);
    view.CheckExpansion(next);
    for (const auto& term : next) {
        if (view.groups.contains(term)) continue;
        const auto& id = term.second;
        FWP_BYTE_BLOB blob{static_cast<UINT32>((id.size() + 1) * sizeof(wchar_t)),
                           reinterpret_cast<UINT8*>(const_cast<wchar_t*>(id.c_str()))};
        for (const auto& layer : Layers) {
            Put(engine.handle, layer, false, 4, true,
                {AppCondition(&blob, term.first ? FWP_MATCH_PREFIX : FWP_MATCH_EQUAL)});
        }
    }
    // Ensure the resulting state remains readable within the protocol bounds.
    const auto checked = ReadSelection(engine.handle);
    for (const auto& term : next) RequireShape(checked.groups.contains(term));
}
#ifndef NF_GUARD_FIXTURE
void ArmSelected(int argc, wchar_t** argv, bool commit) {
    const auto next = Proposed(argc, argv);
    Engine engine;
    Transaction txn(engine.handle);
    Extend(engine, next);
    if (commit) txn.Commit();
}
#endif
