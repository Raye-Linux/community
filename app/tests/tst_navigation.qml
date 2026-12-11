import QtQuick
import QtTest
import "../navigation.js" as Nav

TestCase {
    name: "Navigation"
    readonly property var allowed: ["https://community.rayelinux.com", "https://account.rayelinux.com"]

    function test_chat_and_sign_in_stay_in_the_window() {
        compare(Nav.decide("https://community.rayelinux.com/", allowed), "stay");
        compare(Nav.decide("https://community.rayelinux.com/auth/callback#ticket=x", allowed), "stay");
        compare(Nav.decide("https://account.rayelinux.com/account/community/ticket?state=s", allowed), "stay");
        compare(Nav.decide("https://COMMUNITY.rayelinux.com:443/x", allowed), "stay");
    }

    function test_other_sites_go_to_the_browser() {
        compare(Nav.decide("https://rayelinux.com/", allowed), "browser");
        compare(Nav.decide("http://community.rayelinux.com/", allowed), "browser", "same host, plain http");
        compare(Nav.decide("https://community.rayelinux.com.evil.test/", allowed), "browser");
        compare(Nav.decide("https://evil.test/?u=https://community.rayelinux.com", allowed), "browser");
        
        compare(Nav.decide("https://community.rayelinux.com:8443/", allowed), "browser");
    }

    function test_what_is_not_a_web_page_is_refused() {
        compare(Nav.decide("file:///etc/passwd", allowed), "refuse");
        compare(Nav.decide("javascript:alert(1)", allowed), "refuse");
        compare(Nav.decide("data:text/html,<b>x</b>", allowed), "refuse");
        compare(Nav.decide("", allowed), "refuse");
        compare(Nav.decide("https://community.rayelinux.com@evil.test/", allowed), "refuse", "an address with a user name");
    }

    function test_files_from_the_chat_can_be_downloaded() {
        const home = "https://community.rayelinux.com";
        verify(Nav.mayDownload("https://community.rayelinux.com/_matrix/client/v1/media/download/rayelinux.com/abc", home));
        verify(Nav.mayDownload("blob:https://community.rayelinux.com/6f1c2d3e-0000-4000-8000-000000000000", home));
        verify(!Nav.mayDownload("https://evil.test/file.exe", home));
        verify(!Nav.mayDownload("blob:https://evil.test/6f1c2d3e", home));
        verify(!Nav.mayDownload("file:///etc/passwd", home));
        verify(!Nav.mayDownload("", home));
    }

    function test_addresses_from_the_command_line() {
        compare(Nav.setting(["qml", "--url=http://127.0.0.1:18790/"], "url", "https://d"), "http://127.0.0.1:18790");
        compare(Nav.setting(["--url=https://chat.example.test"], "url", "https://d"), "https://chat.example.test");
        compare(Nav.setting(["--url=http://chat.example.test"], "url", "https://d"), "https://d", "plain http off the loopback");
        compare(Nav.setting(["--url=file:///tmp/x"], "url", "https://d"), "https://d");
        compare(Nav.setting([], "url", "https://d"), "https://d");
    }
}
