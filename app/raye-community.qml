// Raye Community on the desktop: the chat page in its own window, with its
// own saved sign-in. Run by the Qt QML runtime from the Start entry.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Window
import QtWebEngine
import "navigation.js" as Nav

ApplicationWindow {
    id: win
    width: 1100
    height: 720
    minimumWidth: 420
    minimumHeight: 360
    visible: true
    title: "Raye Community"
    color: "#111114"

    readonly property string home: Nav.setting(Qt.application.arguments, "url", "https://community.rayelinux.com")
    readonly property string account: Nav.setting(Qt.application.arguments, "account", "https://account.rayelinux.com")
    readonly property var allowed: [home, account]
    property bool failed: false
    readonly property bool fr: Qt.locale().name.substring(0, 2) === "fr"

    // Disk-based only once it has a name: switched here, before the first
    // page, so the sign-in is saved and survives a restart.
    Component.onCompleted: {
        profile.offTheRecord = false;
        view.url = win.home;
    }

    Shortcut {
        sequences: [StandardKey.Quit, "Ctrl+W"]
        onActivated: Qt.quit()
    }

    // Its own saved sign-in, apart from any browser.
    WebEngineProfile {
        id: profile
        storageName: "raye-community"
        persistentCookiesPolicy: WebEngineProfile.ForcePersistentCookies
        httpCacheType: WebEngineProfile.DiskHttpCache
    }

    WebEngineView {
        id: view
        anchors.fill: parent
        profile: profile
        backgroundColor: "#111114"
        settings.javascriptCanOpenWindows: false
        settings.localContentCanAccessRemoteUrls: false
        settings.localContentCanAccessFileUrls: false
        settings.pluginsEnabled: false
        settings.screenCaptureEnabled: false

        onNavigationRequested: function (request) {
            if (!request.isMainFrame)
                return;
            var where = Nav.decide(request.url, win.allowed);
            if (where === "stay")
                return;
            request.action = WebEngineNavigationRequest.IgnoreRequest;
            if (where === "browser")
                Qt.openUrlExternally(request.url);
        }
        onNewWindowRequested: function (request) {
            if (Nav.decide(request.requestedUrl, []) === "browser")
                Qt.openUrlExternally(request.requestedUrl);
        }
        onPermissionRequested: function (permission) {
            permission.deny();
        }
        onLoadingChanged: function (info) {
            if (info.status === WebEngineView.Load && info.errorDomain !== WebEngineView.NoErrorDomain) {
                var clientHttp = info.errorDomain === WebEngineLoadingInfo.HttpsStatusCodeDomain
                    && info.errorcode >= 400 && info.errorcode < 500;
                win.failed = !clientHttp;
            } else if (info.status === WebEngineView.LoadSucceededStatus) {
                win.failed = false;
            }
        }
        onTitleChanged: win.title = title ? title : "Raye Community"
    }

    Rectangle {
        anchors.fill: parent
        visible: win.failed
        color: "#111114"
        ColumnLayout {
            anchors.centerIn: parent
            spacing: 14
            Label {
                Layout.alignment: Qt.AlignHCenter
                text: win.fr ? "Raye Community est injoignable pour le moment." : "Raye Community can't be reached right now."
                color: "#f2f2f5"
                font.pixelSize: 18
            }
            Label {
                Layout.alignment: Qt.AlignHCenter
                text: win.fr ? "Vérifiez votre connexion, puis réessayez." : "Check your connection, then try again."
                color: "#a8a8b3"
            }
            Button {
                Layout.alignment: Qt.AlignHCenter
                text: win.fr ? "Réessayer" : "Try again"
                onClicked: { win.failed = false; view.url = win.home; view.reload(); }
            }
        }
    }
}
