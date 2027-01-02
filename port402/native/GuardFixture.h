// Separate executable, not linked to the client or included in the ZIP.
// A distinct sublayer with an abort-only transaction. Commit is deleted at
// compile time; the only path condition is the isolated VM's own test runner.
#include <filesystem>
#include <fstream>
namespace fs=std::filesystem;
void ExpectRefusal(auto action) {
    try { action(); } catch (const std::invalid_argument&) {return;}
    throw std::runtime_error("Expected refusal");
}
void ConfirmEmpty(HANDLE h) {
    FWPM_SUBLAYER0* layer=nullptr;
    auto rc=FwpmSubLayerGetByKey0(h,&SubLayer,&layer);
    if (layer) FwpmFreeMemory0(reinterpret_cast<void**>(&layer));
    RequireShape(rc==FWP_E_SUBLAYER_NOT_FOUND && ExistingRules(h).empty());
}
int wmain(int argc, wchar_t**) {
    try {
        std::array<wchar_t,256> computer{};
        DWORD n=static_cast<DWORD>(computer.size());
        const auto dir = fs::current_path();
        RequireShape(argc==1 && GetComputerNameW(computer.data(),&n) &&
            std::wstring(computer.data())==L"DESKTOP-BEKIN16" &&
            dir.parent_path().filename()==L"NespamfixRustLab" &&
            dir.filename().wstring().starts_with(L"Rust406UpdatesEngineGuard"));
        std::wstring file=(dir/L"tests.exe").wstring();
        wchar_t label[]=L"Rust406GuardNonexistentA.exe";
        wchar_t path[]=L"--path";
        wchar_t* args[]={nullptr,nullptr,nullptr,nullptr,nullptr,label,path,file.data()};
        const auto targets=Proposed(8,args);
        Engine engine;
        ConfirmEmpty(engine.handle);
        std::string first;
        {
            Transaction rollback(engine.handle);
            Extend(engine,targets);
            auto view=ReadSelection(engine.handle);
            RequireShape(view.groups.size()==2 && view.ids.size()==8 && view.CanRelease(view.wire));
            first=view.wire;
            Extend(engine,targets);
            RequireShape(ReadSelection(engine.handle).wire==first);
            Selected narrow={{true,L"\\rust406guardnonexistentb.exe"}};
            ExpectRefusal([&]{Extend(engine,narrow);});
            RequireShape(ReadSelection(engine.handle).wire==first);
            auto expansion=narrow;
            expansion.emplace(true,L"\\rust406guardnonexistenta.exe");
            Extend(engine,expansion);
            auto extended=ReadSelection(engine.handle);
            RequireShape(extended.groups.size()==3 && !extended.CanRelease(first));
            for (const auto& app:targets) RequireShape(extended.groups.contains(app));
            auto busy=extended;
            busy.dynamic=true;
            RequireShape(!busy.CanRelease(busy.wire));
            auto broken=extended;
            broken.groups.begin()->second[0]=0;
            ExpectRefusal([&]{broken.Validate();});
            // Remove and recreate the exact original selection inside the same
            // abort-only transaction. Its revision must be different (ABA).
            for (auto id:extended.ids) Check(FwpmFilterDeleteById0(engine.handle,id));
            Extend(engine,targets);
            auto again=ReadSelection(engine.handle);
            RequireShape(again.groups==view.groups && !again.CanRelease(first));
            RequireShape(again.CanRelease(again.wire));
            for (auto id:again.ids) Check(FwpmFilterDeleteById0(engine.handle,id));
            Check(FwpmSubLayerDeleteByKey0(engine.handle,&SubLayer));
        }
        ConfirmEmpty(engine.handle);
        std::ofstream out("guard-fixture.bin",std::ios::binary);
        RequireShape(static_cast<bool>(out.write(first.data(),first.size()).flush()));
        std::cout << "WFP fixture: expansion, preserved helper, narrowing refusal, stale request, ABA, dynamic permit, incomplete layer, abort. 0 committed changes." << std::endl;
        return 0;
    } catch (const WfpError& e) {
        std::cerr << "WFP error " << std::hex << e.code << std::endl;
    } catch (const std::exception& e) {std::cerr << e.what() << std::endl;}
    return 1;
}
