#include <QApplication>
#include <QDBusConnection>
#include <QDBusInterface>
#include <QDBusReply>
#include <QIcon>
#include <QMenu>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QSystemTrayIcon>
#include <QtWebEngineQuick/qtwebenginequickglobal.h>

namespace {
constexpr auto service = "com.rayelinux.Community";
constexpr auto objectPath = "/com/rayelinux/Community";
constexpr auto notifications = "org.freedesktop.Notifications";
constexpr auto notificationsPath = "/org/freedesktop/Notifications";
}

class Desktop : public QObject
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "com.rayelinux.Community")

public:
    Desktop()
        : tray(QIcon::fromTheme("raye-community")),
          notifier(notifications, notificationsPath, notifications, QDBusConnection::sessionBus())
    {
        menu.addAction(tr("Open Raye Community"), this, &Desktop::Activate);
        menu.addAction(tr("Quit"), qApp, &QApplication::quit);
        tray.setToolTip(tr("Raye Community"));
        tray.setContextMenu(&menu);
        tray.show();
        connect(&tray, &QSystemTrayIcon::activated, this, [this](auto reason) {
            if (reason == QSystemTrayIcon::Trigger || reason == QSystemTrayIcon::DoubleClick)
                Activate();
        });

        auto bus = QDBusConnection::sessionBus();
        bus.connect(notifications, notificationsPath, notifications, "ActionInvoked",
                    this, SLOT(actionInvoked(uint,QString)));
        bus.connect(notifications, notificationsPath, notifications, "NotificationClosed",
                    this, SLOT(notificationFinished(uint,uint)));
    }

    Q_INVOKABLE bool hasTray() const { return QSystemTrayIcon::isSystemTrayAvailable(); }

    Q_INVOKABLE uint notify(const QString &title, const QString &body)
    {
        if (!notifier.isValid())
            return 0;
        const QVariantMap hints{{"desktop-entry", "raye-community"}};
        const QStringList actions{"default", tr("Open")};
        const QDBusReply<uint> reply = notifier.call(
            "Notify", "Raye Community", uint(0), "raye-community",
            title.toHtmlEscaped(), body.toHtmlEscaped(), actions, hints, 7000);
        return reply.isValid() ? reply.value() : 0;
    }

    Q_INVOKABLE void closeNotification(uint id)
    {
        notifier.asyncCall("CloseNotification", id);
    }

public slots:
    Q_SCRIPTABLE void Activate() { emit showWindow(); }

signals:
    void showWindow();
    void notificationClicked(uint id);
    void notificationClosed(uint id);

private slots:
    void actionInvoked(uint id, const QString &action)
    {
        if (action == "default")
            emit notificationClicked(id);
    }

    void notificationFinished(uint id, uint) { emit notificationClosed(id); }

private:
    QMenu menu;
    QSystemTrayIcon tray;
    QDBusInterface notifier;
};

int main(int argc, char *argv[])
{
    QtWebEngineQuick::initialize();
    QApplication app(argc, argv);
    app.setApplicationName("raye-community");
    app.setDesktopFileName("raye-community");
    app.setQuitOnLastWindowClosed(false);

    auto bus = QDBusConnection::sessionBus();
    if (bus.isConnected() && !bus.registerService(service)) {
        if (!app.arguments().contains("--background")) {
            QDBusInterface running(service, objectPath, service, bus);
            const auto result = running.call("Activate");
            return result.type() == QDBusMessage::ErrorMessage ? 1 : 0;
        }
        return 0;
    }

    Desktop desktop;
    bus.registerObject(objectPath, &desktop, QDBusConnection::ExportScriptableSlots);
    QQmlApplicationEngine engine;
    engine.rootContext()->setContextProperty("desktop", &desktop);
    engine.load(QUrl::fromLocalFile("/usr/share/raye-community/raye-community.qml"));
    if (engine.rootObjects().isEmpty())
        return 1;
    return app.exec();
}

#include "main.moc"
