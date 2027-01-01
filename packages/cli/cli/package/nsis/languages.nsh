; Windows' display language picks one of these, English when it is none of them. Their own texts come with NSIS.

!macro LANGUAGE NAME ID RUNNING IN_USE OLD_WINDOWS WRONG_CPU UNINSTALL
  !insertmacro MUI_LANGUAGE "${NAME}"
  LangString AppRunning ${LANG_${ID}} `${RUNNING}`
  LangString FilesInUse ${LANG_${ID}} `${IN_USE}`
  LangString OldWindows ${LANG_${ID}} `${OLD_WINDOWS}`
  LangString WrongCpu ${LANG_${ID}} `${WRONG_CPU}`
  LangString ConfirmUninstall ${LANG_${ID}} `${UNINSTALL}`
!macroend

!insertmacro LANGUAGE English ENGLISH \
  "$(^NameDA) is still open. Click OK to close it and continue." \
  "Some files of $(^NameDA) are in use. Close the programs that use them, then try again." \
  "$(^NameDA) needs Windows 10 version 1809 or later." \
  "This version of $(^NameDA) is for ${APP_ARCH} computers and does not run on this one." \
  "Uninstall $(^NameDA)?"

!insertmacro LANGUAGE German GERMAN \
  "$(^NameDA) ist noch geöffnet. Klicken Sie auf OK, um die App zu schließen und fortzufahren." \
  "Einige Dateien von $(^NameDA) werden noch verwendet. Schließen Sie die Programme, die darauf zugreifen, und versuchen Sie es erneut." \
  "$(^NameDA) benötigt Windows 10 Version 1809 oder neuer." \
  "Diese Version von $(^NameDA) ist für ${APP_ARCH}-Computer und läuft nicht auf diesem Computer." \
  "$(^NameDA) deinstallieren?"

!insertmacro LANGUAGE French FRENCH \
  "$(^NameDA) est encore ouvert. Cliquez sur OK pour le fermer et continuer." \
  "Certains fichiers de $(^NameDA) sont en cours d'utilisation. Fermez les programmes qui les utilisent, puis réessayez." \
  "$(^NameDA) nécessite Windows 10 version 1809 ou ultérieure." \
  "Cette version de $(^NameDA) est destinée aux ordinateurs ${APP_ARCH} et ne fonctionne pas sur celui-ci." \
  "Désinstaller $(^NameDA) ?"

!insertmacro LANGUAGE Spanish SPANISH \
  "$(^NameDA) sigue abierto. Haga clic en Aceptar para cerrarlo y continuar." \
  "Algunos archivos de $(^NameDA) están en uso. Cierre los programas que los utilizan e inténtelo de nuevo." \
  "$(^NameDA) requiere Windows 10, versión 1809 o posterior." \
  "Esta versión de $(^NameDA) es para equipos ${APP_ARCH} y no funciona en este." \
  "¿Desinstalar $(^NameDA)?"

!insertmacro LANGUAGE Italian ITALIAN \
  "$(^NameDA) è ancora aperto. Fare clic su OK per chiuderlo e continuare." \
  "Alcuni file di $(^NameDA) sono in uso. Chiudere i programmi che li utilizzano e riprovare." \
  "$(^NameDA) richiede Windows 10 versione 1809 o successiva." \
  "Questa versione di $(^NameDA) è per computer ${APP_ARCH} e non funziona su questo." \
  "Disinstallare $(^NameDA)?"

!insertmacro LANGUAGE PortugueseBR PORTUGUESEBR \
  "$(^NameDA) ainda está aberto. Clique em OK para fechá-lo e continuar." \
  "Alguns arquivos de $(^NameDA) estão em uso. Feche os programas que os utilizam e tente novamente." \
  "$(^NameDA) requer o Windows 10 versão 1809 ou posterior." \
  "Esta versão de $(^NameDA) é para computadores ${APP_ARCH} e não funciona neste." \
  "Desinstalar $(^NameDA)?"

!insertmacro LANGUAGE Russian RUSSIAN \
  "Приложение $(^NameDA) ещё открыто. Нажмите «ОК», чтобы закрыть его и продолжить." \
  "Некоторые файлы $(^NameDA) заняты. Закройте программы, которые их используют, и повторите попытку." \
  "Для $(^NameDA) нужна Windows 10 версии 1809 или новее." \
  "Эта версия $(^NameDA) предназначена для компьютеров ${APP_ARCH} и не работает на этом." \
  "Удалить $(^NameDA)?"

!insertmacro LANGUAGE Polish POLISH \
  "Aplikacja $(^NameDA) jest nadal otwarta. Kliknij OK, aby ją zamknąć i kontynuować." \
  "Niektóre pliki aplikacji $(^NameDA) są używane. Zamknij programy, które z nich korzystają, i spróbuj ponownie." \
  "Aplikacja $(^NameDA) wymaga systemu Windows 10 w wersji 1809 lub nowszej." \
  "Ta wersja aplikacji $(^NameDA) jest przeznaczona dla komputerów ${APP_ARCH} i nie działa na tym komputerze." \
  "Odinstalować aplikację $(^NameDA)?"

!ifdef MULTIUSER_INSTALLMODEPAGE
  ; The only one of these languages for which NSIS has no texts of this page.
  !define MULTIUSER_TEXT_INSTALLMODE_TITLE "Kullanıcıları Seçin"
  !define MULTIUSER_TEXT_INSTALLMODE_SUBTITLE "$(^NameDA) uygulamasını hangi kullanıcılar için kurmak istediğinizi seçin."
  !define MULTIUSER_INNERTEXT_INSTALLMODE_TOP "$(^NameDA) uygulamasını yalnızca kendiniz için mi yoksa bu bilgisayarın tüm kullanıcıları için mi kurmak istediğinizi seçin. $(^ClickNext)"
  !define MULTIUSER_INNERTEXT_INSTALLMODE_ALLUSERS "Bu bilgisayarı kullanan herkes için kur"
  !define MULTIUSER_INNERTEXT_INSTALLMODE_CURRENTUSER "Yalnızca benim için kur"
!endif
!insertmacro LANGUAGE Turkish TURKISH \
  "$(^NameDA) hâlâ açık. Kapatıp devam etmek için Tamam'a tıklayın." \
  "Bazı $(^NameDA) dosyaları kullanımda. Bunları kullanan programları kapatıp yeniden deneyin." \
  "$(^NameDA) için Windows 10 sürüm 1809 veya üzeri gerekir." \
  "$(^NameDA) uygulamasının bu sürümü ${APP_ARCH} bilgisayarlar içindir ve bu bilgisayarda çalışmaz." \
  "$(^NameDA) kaldırılsın mı?"

!insertmacro LANGUAGE Japanese JAPANESE \
  "$(^NameDA) がまだ開いています。[OK] をクリックすると、閉じて続行します。" \
  "$(^NameDA) の一部のファイルが使用中です。使用しているプログラムを閉じてから、もう一度お試しください。" \
  "$(^NameDA) には Windows 10 バージョン 1809 以降が必要です。" \
  "このバージョンの $(^NameDA) は ${APP_ARCH} コンピューター用で、このコンピューターでは動作しません。" \
  "$(^NameDA) をアンインストールしますか?"

!insertmacro LANGUAGE Korean KOREAN \
  "$(^NameDA)이(가) 아직 열려 있습니다. 닫고 계속하려면 [확인]을 클릭하세요." \
  "$(^NameDA)의 일부 파일이 사용 중입니다. 파일을 사용하는 프로그램을 닫고 다시 시도하세요." \
  "$(^NameDA)에는 Windows 10 버전 1809 이상이 필요합니다." \
  "이 버전의 $(^NameDA)은(는) ${APP_ARCH} 컴퓨터용이며 이 컴퓨터에서는 실행되지 않습니다." \
  "$(^NameDA)을(를) 제거할까요?"

!insertmacro LANGUAGE SimpChinese SIMPCHINESE \
  "$(^NameDA) 仍在运行。单击“确定”将其关闭并继续。" \
  "$(^NameDA) 的部分文件正在使用中。请关闭使用这些文件的程序，然后重试。" \
  "$(^NameDA) 需要 Windows 10 版本 1809 或更高版本。" \
  "此版本的 $(^NameDA) 适用于 ${APP_ARCH} 计算机，无法在此计算机上运行。" \
  "是否卸载 $(^NameDA)？"

!insertmacro LANGUAGE TradChinese TRADCHINESE \
  "$(^NameDA) 仍在執行。按一下 [確定] 以關閉並繼續。" \
  "$(^NameDA) 的部分檔案正在使用中。請關閉使用這些檔案的程式，然後重試。" \
  "$(^NameDA) 需要 Windows 10 版本 1809 或更新版本。" \
  "此版本的 $(^NameDA) 適用於 ${APP_ARCH} 電腦，無法在這台電腦上執行。" \
  "要解除安裝 $(^NameDA) 嗎？"
