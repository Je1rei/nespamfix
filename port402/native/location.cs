// Layout of Windows SDK locationapi.h, mirrored from Services/HomeLocation.cs.
using System;
using System.Runtime.InteropServices;
using System.Globalization;
public static class NespamfixPosition {
    public static string Read() {
        object provider=null,report=null;
        try{
            provider=Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("E5B8E079-EE6D-4E33-A438-C87F2E959254"),true));
            var id=typeof(ILatLongReport).GUID;
            ((ILocation)provider).GetReport(ref id,out report);
            var position=(ILatLongReport)report;
            SystemTime t; position.GetTimestamp(out t);
            var time=new DateTime(t.Year,t.Month,t.Day,t.Hour,t.Minute,t.Second,DateTimeKind.Utc);
            if((DateTime.UtcNow-time).Duration()>TimeSpan.FromMinutes(30))return "";
            double lat,lon,radius;
            position.GetErrorRadius(out radius);
            if(!(radius>=0&&radius<=100000))return "";
            position.GetLatitude(out lat);position.GetLongitude(out lon);
            return string.Format(CultureInfo.InvariantCulture,"{0} {1}",lat,lon);
        }catch(Exception){return "";}
        finally{
            if(report!=null&&Marshal.IsComObject(report))Marshal.ReleaseComObject(report);
            if(provider!=null&&Marshal.IsComObject(provider))Marshal.ReleaseComObject(provider);
        }
    }
    [ComImport, Guid("AB2ECE69-56D9-4F28-B525-DE1B0EE44237"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ILocation
    {
        void RegisterForReport(IntPtr sink, ref Guid type, uint interval);
        void UnregisterForReport(ref Guid type);
        void GetReport(ref Guid type, [MarshalAs(UnmanagedType.IUnknown)] out object report);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SystemTime
    {
        internal ushort Year, Month, DayOfWeek, Day, Hour, Minute, Second, Milliseconds;
    }

    [ComImport, Guid("7FED806D-0EF8-4F07-80AC-36A0BEAE3134"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ILatLongReport
    {
        void GetSensorID(out Guid id);
        void GetTimestamp(out SystemTime time);
        void GetValue(IntPtr key, IntPtr value);
        void GetLatitude(out double value);
        void GetLongitude(out double value);
        void GetErrorRadius(out double value);
    }
}