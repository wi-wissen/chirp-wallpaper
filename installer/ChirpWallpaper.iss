; Chirp Wallpaper installer (Inno Setup 6).
;
;   iscc /DAppVersion=0.3.0 /DExeSource=..\target\release\ChirpWallpaper.exe installer\ChirpWallpaper.iss
;
; Installs the app for all users of the computer: program folder, Start menu,
; start at every sign-in, lock screen and start-up task for everyone (done by
; "ChirpWallpaper.exe --setup-machine"), uninstall from the Windows settings.
;
; Silent installation, e.g. with a blue screen:
;   ChirpWallpaper-Setup.exe /VERYSILENT /PICTURE=color:#0063B1
; /PICTURE= bing | edge | color:#RRGGBB | file:C:\path\picture.jpg

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef ExeSource
  #define ExeSource "..\target\release\ChirpWallpaper.exe"
#endif

[Setup]
AppId={{6F2B8C41-3D7A-4E59-9B1C-2A8E5D4F7C03}
AppName=Chirp Wallpaper
AppVersion={#AppVersion}
AppVerName=Chirp Wallpaper {#AppVersion}
AppPublisher=Chirp Wallpaper
AppPublisherURL=https://chirp-wallpaper.wi7.net/
AppSupportURL=https://github.com/wi-wissen/chirp-wallpaper
DefaultDirName={autopf}\Chirp Wallpaper
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\installer
#ifdef Screenshot
; Test build for CI screenshots: opens directly on the picture page.
OutputBaseFilename=ChirpWallpaper-Setup-Screenshot
DisableDirPage=yes
#else
OutputBaseFilename=ChirpWallpaper-Setup
LicenseFile=..\LICENSE
#endif
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\ChirpWallpaper.exe
UninstallDisplayName=Chirp Wallpaper
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
CloseApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"

[CustomMessages]
en.PictureTitle=Picture
de.PictureTitle=Bild
en.PictureDesc=What desktop and lock screen show for all users of this computer.
de.PictureDesc=Was Desktop und Sperrbildschirm für alle Benutzer dieses Computers zeigen.
en.SourceBing=Bing – a new picture every day with a description
de.SourceBing=Bing – jeden Tag ein neues Bild mit Beschreibung
en.SourceEdge=Microsoft Edge – a new landscape every day with its title
de.SourceEdge=Microsoft Edge – jeden Tag eine neue Landschaft mit Titel
en.SourcePicture=Own picture – a picture from this computer
de.SourcePicture=Eigenes Bild – ein Bild von diesem Computer
en.SourceColor=Solid colour – a calm colour
de.SourceColor=Volltonfarbe – eine ruhige Farbe
en.PictureChoose=Choose picture …
de.PictureChoose=Bild auswählen …
en.PictureFiles=Pictures
de.PictureFiles=Bilder
en.PictureMissing=Please choose a picture.
de.PictureMissing=Bitte wähle ein Bild aus.
en.ColorLabel=Colour:
de.ColorLabel=Farbe:
en.LaterNote=You can change this later in the app’s settings.
de.LaterNote=Du kannst das später in den Einstellungen der App ändern.
en.SettingUp=Setting up for all users …
de.SettingUp=Wird für alle Benutzer eingerichtet …
en.LaunchApp=Open Chirp Wallpaper
de.LaunchApp=Chirp Wallpaper öffnen

[Files]
Source: "{#ExeSource}"; DestDir: "{app}"; DestName: "ChirpWallpaper.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Chirp Wallpaper"; Filename: "{app}\ChirpWallpaper.exe"

[Run]
Filename: "{app}\ChirpWallpaper.exe"; Parameters: "--setup-machine {code:PictureArgs}"; StatusMsg: "{cm:SettingUp}"; Flags: runhidden waituntilterminated
Filename: "{app}\ChirpWallpaper.exe"; Description: "{cm:LaunchApp}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM ChirpWallpaper.exe"; Flags: runhidden waituntilterminated; RunOnceId: "StopApp"
Filename: "{app}\ChirpWallpaper.exe"; Parameters: "--remove-machine"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveMachine"

[Code]
const
  ColorCount = 24;
  DefaultColor = 12; { #0063B1, Windows blue }

var
  PicturePage: TWizardPage;
  SourceButtons: array[0..3] of TNewRadioButton;
  FileEdit: TNewEdit;
  FileButton: TNewButton;
  ColorLabel: TNewStaticText;
  ColorBox: TNewComboBox;
  ColorPreview: TBitmapImage;
  Colors: array[0..23] of String;

procedure FillColors;
begin
  Colors[0] := '#FF8C00'; Colors[1] := '#E81123'; Colors[2] := '#D13438'; Colors[3] := '#C30052';
  Colors[4] := '#BF0077'; Colors[5] := '#9A0089'; Colors[6] := '#881798'; Colors[7] := '#744DA9';
  Colors[8] := '#10893E'; Colors[9] := '#107C10'; Colors[10] := '#018574'; Colors[11] := '#2D7D9A';
  Colors[12] := '#0063B1'; Colors[13] := '#6B69D6'; Colors[14] := '#8E8CD8'; Colors[15] := '#8764B8';
  Colors[16] := '#038387'; Colors[17] := '#486860'; Colors[18] := '#525E54'; Colors[19] := '#7E735F';
  Colors[20] := '#4C4A48'; Colors[21] := '#515C6B'; Colors[22] := '#4A5459'; Colors[23] := '#000000';
end;

{ '#RRGGBB' -> TColor ($00BBGGRR) }
function HexToColor(Hex: String): TColor;
var
  R, G, B: Integer;
begin
  R := StrToIntDef('$' + Copy(Hex, 2, 2), 0);
  G := StrToIntDef('$' + Copy(Hex, 4, 2), 0);
  B := StrToIntDef('$' + Copy(Hex, 6, 2), 0);
  Result := R + G * 256 + B * 65536;
end;

function IsHexColor(Text: String): Boolean;
var
  I: Integer;
begin
  Result := (Length(Text) = 7) and (Text[1] = '#');
  if Result then
    for I := 2 to 7 do
      if Pos(Uppercase(Copy(Text, I, 1)), '0123456789ABCDEF') = 0 then
        Result := False;
end;

function SelectedSource: Integer;
var
  I: Integer;
begin
  Result := 0;
  for I := 0 to 3 do
    if SourceButtons[I].Checked then
      Result := I;
end;

procedure UpdateControls;
var
  Source: Integer;
begin
  { Checking a choice while the page is still being built calls this too. }
  if (FileEdit = nil) or (ColorBox = nil) or (ColorPreview = nil) then
    Exit;
  Source := SelectedSource;
  FileEdit.Visible := Source = 2;
  FileButton.Visible := Source = 2;
  ColorLabel.Visible := Source = 3;
  ColorBox.Visible := Source = 3;
  ColorPreview.Visible := Source = 3;
  if ColorBox.ItemIndex >= 0 then
    ColorPreview.BackColor := HexToColor(ColorBox.Items[ColorBox.ItemIndex]);
end;

procedure SourceClick(Sender: TObject);
begin
  UpdateControls;
end;

procedure ColorChange(Sender: TObject);
begin
  UpdateControls;
end;

procedure FileButtonClick(Sender: TObject);
var
  FileName: String;
begin
  FileName := FileEdit.Text;
  if GetOpenFileName('', FileName, '', CustomMessage('PictureFiles') + ' (*.jpg;*.jpeg;*.png)|*.jpg;*.jpeg;*.png', 'jpg') then
    FileEdit.Text := FileName;
end;

{ /PICTURE=bing | edge | color:#RRGGBB | file:C:\path }
procedure ApplyParameter;
var
  Value, Hex: String;
  I: Integer;
begin
  Value := ExpandConstant('{param:PICTURE|}');
  if Value = '' then
    Exit;
  if CompareText(Value, 'edge') = 0 then
    SourceButtons[1].Checked := True
  else if CompareText(Copy(Value, 1, 5), 'file:') = 0 then
  begin
    SourceButtons[2].Checked := True;
    FileEdit.Text := Copy(Value, 6, Length(Value));
  end
  else if CompareText(Copy(Value, 1, 6), 'color:') = 0 then
  begin
    SourceButtons[3].Checked := True;
    Hex := Uppercase(Copy(Value, 7, 7));
    if IsHexColor(Hex) then
    begin
      ColorBox.ItemIndex := -1;
      for I := 0 to ColorBox.Items.Count - 1 do
        if ColorBox.Items[I] = Hex then
          ColorBox.ItemIndex := I;
      if ColorBox.ItemIndex < 0 then
      begin
        ColorBox.Items.Add(Hex);
        ColorBox.ItemIndex := ColorBox.Items.Count - 1;
      end;
    end;
  end
  else
    SourceButtons[0].Checked := True;
end;

procedure InitializeWizard;
var
  I, Top: Integer;
  Captions: array[0..3] of String;
  Note: TNewStaticText;
begin
  FillColors;
  PicturePage := CreateCustomPage(wpSelectDir, CustomMessage('PictureTitle'), CustomMessage('PictureDesc'));
  Captions[0] := CustomMessage('SourceBing');
  Captions[1] := CustomMessage('SourceEdge');
  Captions[2] := CustomMessage('SourcePicture');
  Captions[3] := CustomMessage('SourceColor');
  Top := 0;
  for I := 0 to 3 do
  begin
    SourceButtons[I] := TNewRadioButton.Create(PicturePage);
    SourceButtons[I].Parent := PicturePage.Surface;
    SourceButtons[I].Caption := Captions[I];
    SourceButtons[I].Left := 0;
    SourceButtons[I].Top := Top;
    SourceButtons[I].Width := PicturePage.SurfaceWidth;
    SourceButtons[I].Height := ScaleY(20);
    SourceButtons[I].OnClick := @SourceClick;
    Top := Top + ScaleY(26);
  end;
  SourceButtons[0].Checked := True;
  Top := Top + ScaleY(8);

  FileEdit := TNewEdit.Create(PicturePage);
  FileEdit.Parent := PicturePage.Surface;
  FileEdit.Left := ScaleX(18);
  FileEdit.Top := Top;
  FileEdit.Width := PicturePage.SurfaceWidth - ScaleX(18) - ScaleX(150);
  FileButton := TNewButton.Create(PicturePage);
  FileButton.Parent := PicturePage.Surface;
  FileButton.Caption := CustomMessage('PictureChoose');
  FileButton.Left := PicturePage.SurfaceWidth - ScaleX(140);
  FileButton.Top := Top - ScaleY(1);
  FileButton.Width := ScaleX(140);
  FileButton.Height := ScaleY(25);
  FileButton.OnClick := @FileButtonClick;

  ColorLabel := TNewStaticText.Create(PicturePage);
  ColorLabel.Parent := PicturePage.Surface;
  ColorLabel.Caption := CustomMessage('ColorLabel');
  ColorLabel.Left := ScaleX(18);
  ColorLabel.Top := Top + ScaleY(3);
  ColorBox := TNewComboBox.Create(PicturePage);
  ColorBox.Parent := PicturePage.Surface;
  ColorBox.Style := csDropDownList;
  ColorBox.Left := ScaleX(80);
  ColorBox.Top := Top;
  ColorBox.Width := ScaleX(120);
  for I := 0 to ColorCount - 1 do
    ColorBox.Items.Add(Colors[I]);
  ColorBox.ItemIndex := DefaultColor;
  ColorBox.OnChange := @ColorChange;
  { An empty picture area shows just its background colour. }
  ColorPreview := TBitmapImage.Create(PicturePage);
  ColorPreview.Parent := PicturePage.Surface;
  ColorPreview.Left := ScaleX(210);
  ColorPreview.Top := Top;
  ColorPreview.Width := ScaleX(80);
  ColorPreview.Height := ScaleY(23);

  Note := TNewStaticText.Create(PicturePage);
  Note.Parent := PicturePage.Surface;
  Note.Caption := CustomMessage('LaterNote');
  Note.Left := 0;
  Note.Top := Top + ScaleY(44);
  Note.Width := PicturePage.SurfaceWidth;
  Note.WordWrap := True;

  ApplyParameter;
  UpdateControls;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = PicturePage.ID) and (SelectedSource = 2) and not FileExists(FileEdit.Text) then
  begin
    MsgBox(CustomMessage('PictureMissing'), mbError, MB_OK);
    Result := False;
  end;
end;

{ Arguments for "ChirpWallpaper.exe --setup-machine". }
function PictureArgs(Param: String): String;
begin
  case SelectedSource of
    1: Result := '--source edge';
    2: Result := '--source picture --picture ' + AddQuotes(FileEdit.Text);
    3: Result := '--source color --color ' + ColorBox.Items[ColorBox.ItemIndex];
  else
    Result := '--source bing';
  end;
end;

{ The app runs in every signed-in user's notification area; stop it so the
  program file can be replaced. It starts again at the next sign-in. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM ChirpWallpaper.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;
